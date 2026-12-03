#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! `rune-mac-shell` (`shell-app`) — Daily-driver macOS-inspired MenuBar, Liquid Glass Dock,
//! Sequoia Bento Control Center, Shared Frosted-Glass Popovers, and `Alt + Space` Spotlight Search
//! for Windows 11 (22H2–25H2).
//!
//! Four-Window Rune Architecture (`rune::try_run_windows_with_args`):
//! 1. `"menubar"`   — Fixed `28 DIP` top bar with live Win11 24H2 `NotifyIconSettings` + WIC PNG
//!    system tray, icon-only Volume & Control Center triggers, and `SPI_SETWORKAREA` reservation.
//! 2. `"dock"`      — `128 DIP` bottom transparent overlay with `PinStore`, vertical divider + live
//!    Recycle Bin, localized context menus, Smart Auto-Hide (`true` default), and `WM_NCHITTEST`
//!    click-through.
//! 3. `"popover"`   — Non-activating (`WS_EX_NOACTIVATE`) vibrant (`BackdropStyle::popover()`)
//!    frosted-glass surface for dropdown menus, Sequoia Bento Control Center (`中文 | EN`), and
//!    About This PC, dismissed automatically by `OutsideClickDismissGuard`.
//! 4. `"spotlight"` — Focus-acquiring (`no_activate = false`) `620 DIP` Spotlight launcher toggled
//!    via `--launcher-hotkey` (default `Alt+Space`), dismissed automatically by `FocusDismissSubclass`.

mod apps_launcher;
mod cli;
mod genie_actor;
mod layout;
mod multi_monitor;
pub mod os_services;
mod popovers;
mod spotlight;
mod startup_metrics;
mod state;
mod tray_diag;
mod watchdog;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mimalloc::MiMalloc;
use rune::raw_window_handle::RawWindowHandle;
use rune::{
    App, AppSpec, Cx, Display, El, GpuMemoryPolicy, PointerPress, RunOptions, Tx, WindowHandle,
    WindowOptions, WindowSpec, WindowsWindowOptions,
};
use shell_compositor::{
    BackdropRegion, BackdropStyle, ClickThroughSubclass, CompositorHotkeySpec, DisplayChangeKind,
    DockDragCaptureCancelReason, DockSurfaceEvent, GlobalHotkeyGuard, HOTKEY_MOD_ALT,
    HOTKEY_MOD_NOREPEAT, HOTKEY_MOD_SHIFT, HostBackdropController, InteractiveHitRegions,
    MAX_SAFE_WINDOW_EXTENT_PX, MenuDragTarget, MenuSurfaceEvent, MenuSurfaceSubclass,
    PendingDpiSlot, RectPx, VK_OEM_3_U32, WINDOW_CYCLE_HOTKEY_ID,
    configure_menubar_overlay_window, configure_shell_overlay_window, current_pointer_modifiers,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost, get_hwnd_dpi_scale,
    get_window_rect_px, hit_test_menubar_and_popover_with_card_px, is_alt_key_down,
    is_any_mouse_button_down, notify_window_geometry_sync, notify_window_geometry_sync_at,
    register_tracked_dock_hwnd, release_thread_backdrop_state, reposition_window_px_atomic,
    sample_cursor_client_dip, set_drag_accept_files, set_menubar_fullscreen_hidden,
    set_shell_overlay_fullscreen_hidden, sync_cursor_screen_point,
    sync_window_click_through_ex_style, sync_window_dpi_scale,
};
use shell_ui::{
    APPS_LAUNCHER_HEIGHT_DIP, APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks, AppsLauncherState,
    AudioOutputDeviceItem, BluetoothDeviceViewItem, CONTROL_CENTER_TOTAL_HEIGHT_DIP,
    CONTROL_CENTER_WIDTH_DIP, ControlCenterSheetKind, ControlCenterState,
    DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip, DockCallbacks,
    DockDragCaptureCallback, DockDragOutcome, DockItemState, DockLayoutConfig,
    DockPinReorderCallback, DockPinUnpinCallback, DockState, DownloadsStackClickCallback,
    EthernetAdapterViewItem, MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_W_DIP, MaximizedDockPolicy,
    MenuBarBackdropMode, MenuBarCallbacks, MenuBarPopoverTrigger, MenuBarState,
    MenuBarTriggerKind, NetworkMenuState, NetworkMenuTab, POPOVER_SHADOW_MARGIN_DIP,
    PopoverCallbacks, PopoverContent, PopoverState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightState,
    TrayClickEvent, TrayReorderCommit, UiLocale, VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_WIDTH_DIP,
    WifiNetworkViewItem, apps_launcher_view, compute_dock_pill_bounds_for_layout_with_metrics,
    dock_poll, dock_poll_with_cursor, dock_view, hit_test_menubar_trigger_dip,
    is_virtual_apps_launcher_id,
    menubar::{
        clear_menubar_trigger_rects_for_monitor, hit_test_menubar_trigger_dip_for_monitor,
        menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor,
    },
    menubar_poll, menubar_view, popover_poll, popover_view, spotlight_view,
};
use shell_win32::interaction::{
    CoveredSeamRecallConfig, EdgeSummonSeamInput, compute_cursor_velocity_dip_per_sec,
};
use shell_win32::tray::{
    compute_tray_anchor_pt_phys, compute_tray_click_anchor_pt_phys, forward_tray_click_at_anchor,
};
use shell_win32::{
    AsyncDockIconLoader, ComGuard, DEFAULT_SPOTLIGHT_SCAN_DELAY_MS,
    DisplayDescriptor, DockAppEntry, DockClickAction, DockMigrationAction, DockMigrationConfig,
    DockMigrationController, DockMigrationInput, DockModifiers, DockOrderTracker, DockSnapshot,
    DropTargetEvent, DropZoneEffect, EdgeSummonConfig, EdgeSummonGate, EdgeSummonInput,
    EdgeSummonScenario, ExplorerGuard, ExplorerGuardOptions, ExternalTrayPopupDetector,
    FullscreenOverlayPeek, FullscreenOverlayPeekInput, FullscreenTransitionEvent,
    FullscreenTransitionMachine, GenieMinimizeHook, GlobalHotkeyListener, HotkeySpec,
    HoverGeoContext, IconOverrideStore, InstanceReplaceListener, MenuSessionAction,
    MenuSessionEvent, MenuSessionState, MenuSessionTrigger, MinAnimateSuppressor, MonitorMetrics,
    MonitorTopology, MonitorWindowMode, OleDropTargetGuard, OleThreadGuard, PinStore,
    PopoverReleaseHit, RecentAppStore, ScreenRectPx, ShellSettingsStore, SpotlightIndexer,
    SubOverlayHoldLock, SystemStatus, TrayClickKind, TrayIconEntry,
    TrayStableKey, TrayTracker, WINEVENT_SYSTEM_MENUPOPUPSTART, Win32WindowActionOps,
    WindowFlashEvent, WindowTracker, arm_tray_hover_popup_guard, capture_original_workarea_once,
    capture_window_bgra, cancel_previous_tray_menu_owner, cycle_foreground_app_windows, decide_dock_click,
    detect_system_locale_is_zh, dismiss_lingering_hover_popups_excluding, emergency_restore_all,
    enumerate_all_monitor_metrics, enumerate_notify_icon_settings, enumerate_taskbar_windows,
    execute_dock_click, format_macos_datetime_localized, forward_tray_hover_leave,
    forward_tray_hover_move, forward_tray_hover_move_immediate, forward_tray_hover_open,
    get_cursor_pos_px, get_foreground_info, get_system_status_localized,
    init_shell_logger_with_level, initial_recycle_bin_status, install_menubar_appbar_subclass,
    is_cursor_at_top_wake_edge, is_debug_log_enabled, is_foreground_location_dirty,
    is_manageable_foreground_window, is_native_popup_menu_open, is_window_movesize_active,
    log_info, open_files_with_target, open_recycle_bin, probe_foreground_window_mode,
    prune_dead_app_hidden_hwnds, query_active_focus_monitor, query_monitor_metrics_for_hwnd,
    query_monitor_window_modes, query_recycle_bin_async, query_system_min_animate,
    query_system_reduce_motion, recycle_files, release_thread_audio_endpoint,
    release_thread_tray_uia, resolve_downloads_folder, resolve_tray_hover_owner_context,
    restore_or_reopen_hwnd, set_tray_hover_winevent_watch, signal_previous_shell_instance,
    snapshot_tray_top_level_windows, stabilize_tray_app_popups_excluding,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
    take_pending_genie_recapture_hwnd, trim_process_working_set, unregister_menubar_appbar_hwnd,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LWIN, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER;

use crate::apps_launcher::{AppsLauncherController, build_apps_launcher_callbacks};
use crate::cli::{ShellCliArgs, print_help, should_attach_parent_console};
use crate::genie_actor::{GenieActorGuard, minimize_hwnd_group_direct};
use crate::layout::{
    MAX_GPU_SURFACE_DIM_PX, ShellWindowLayout, compute_shell_layout,
    compute_shell_layout_from_metrics, menubar_interactive_client_rect_px, monitor_changed,
    validate_surface_size_px,
};
use crate::multi_monitor::{
    ForegroundLocationTracker, ForegroundLocationUpdate, SecondaryMenuBarRuntime,
    compute_monitor_shell_layout, format_secondary_menubar_window_key,
    plan_secondary_menubar_reconciliation, resolve_menubar_backdrop_mode,
};
use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController, build_control_center_state,
    build_popover_callbacks, cursor_within_tray_icon, handle_menubar_hover_switch_on_monitor,
    handle_menubar_trigger_on_monitor, handle_window_fan_select_action,
    hard_hide_tray_tooltip_bubble, hide_menubar_network_hover_tooltip, hide_tray_tooltip_bubble,
    open_dock_app_context_menu, open_dock_settings_menu, open_downloads_stack_context_menu,
    open_downloads_stack_popover, open_recycle_bin_context_menu, open_window_fan_on_monitor,
    show_menubar_network_hover_tooltip_on_monitor, show_tray_tooltip_bubble_on_monitor,
    switch_menubar_menu_in_place_on_monitor,
};
use crate::spotlight::{SpotlightController, build_spotlight_callbacks};
use crate::state::{
    DOCK_FISHEYE_HEADROOM_DIP, DockAutoHideInput, DockAutoHideMachine, DockSlotHit, ShellRuntime,
    TopmostReassertCoalescer, UiIconStore, WindowFanAction, WindowFanHoveredSlot,
    WindowFanTickInput, compute_expanded_dock_keep_open_rect_px, is_cursor_at_bottom_wake_edge,
    is_dock_popover_open_global, should_trigger_drop_launch_bounce, sync_apps_launcher_pin,
};
use crate::watchdog::{
    ShellWatchdog, UiStage, enter_ui_stage, monotonic_now_ms, record_ui_heartbeat,
};

/// Use Microsoft's `mimalloc` (v3) as the process-wide Rust global allocator for lower
/// lock contention across UI, compositor, and background Win32 polling threads and faster
/// small/medium frame allocations.
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

/// Extra vertical hit-test headroom (in DIPs) above the resting Dock squircle pill so
/// hovering the upper portion of 1.48x magnified icons never drops into `HTTRANSPARENT`.
const DOCK_HIT_HEADROOM_DIP: f32 = DOCK_FISHEYE_HEADROOM_DIP;

/// Explicit live primary-monitor width in DIPs (stored as `f32::to_bits`, `0` in headless
/// single-window mode) so `App::on_window_geometry` (plain `fn` pointer) always feeds the true
/// monitor width into `DockState::set_monitor_width_dip` instead of the bucketed SwapChain width.
static DOCK_LIVE_MONITOR_WIDTH_DIP_BITS: AtomicU32 = AtomicU32::new(0);

#[inline]
fn publish_live_dock_monitor_width_dip(monitor_width_dip: f32) {
    if monitor_width_dip.is_finite() && monitor_width_dip > 0.0 {
        DOCK_LIVE_MONITOR_WIDTH_DIP_BITS.store(monitor_width_dip.to_bits(), Ordering::Release);
    }
}

#[inline]
fn is_escape_key_down() -> bool {
    // SAFETY: Read-only key-state query; negative return indicates the MSB (`0x8000`) is set.
    unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 }
}

/// Global slot cleared on exit so `App::on_window_geometry` (plain `fn` pointer) can forward
/// MenuBar resize/DPI events to `MenuBarCompositorState`.
static MENUBAR_COMPOSITOR_SLOT: OnceLock<Mutex<Option<Arc<Mutex<MenuBarCompositorState>>>>> =
    OnceLock::new();

type DockBlankRightClickCb = Arc<dyn Fn(f32) + Send + Sync>;

/// Callback slot cleared on exit so right-clicking blank Dock pill area (dividers / end-cap
/// padding, outside any icon) opens the localized Dock Settings context menu on the triggering
/// monitor.
static DOCK_BLANK_RCLICK_SLOT: OnceLock<Mutex<Option<DockBlankRightClickCb>>> = OnceLock::new();

type MultiMonitorReconcileCb = Arc<dyn Fn() + Send + Sync>;

/// STA UI-thread multi-monitor MenuBar & topology reconciliation callback invoked from
/// [`shell_dock_poll`] whenever a debounced (`400 ms`) monitor hot-plug / DPI change comes due.
static MULTI_MONITOR_RECONCILE_SLOT: OnceLock<Mutex<Option<MultiMonitorReconcileCb>>> =
    OnceLock::new();

type DockIconDrainCb = Arc<dyn Fn() -> bool + Send + Sync>;

/// Non-blocking callback draining freshly extracted background Dock/Trash/Downloads icons into
/// shared `rune::Pixels` textures on Rune's STA UI thread (zero Frame-0 stall).
static DOCK_ICON_DRAIN_SLOT: OnceLock<Mutex<Option<DockIconDrainCb>>> = OnceLock::new();

/// Global slot cleared on exit holding the singleton `DockCompositorState` so top-level
/// `WM_APP_STATE_UPDATED` (`DockSurfaceEvent::StateUpdated`) can execute lock-free atomic
/// `SetWindowPos` and deferred DPI/surface resync outside all `Mutex`/`RwLock`/`RefCell` borrows.
static DOCK_COMPOSITOR_SLOT: OnceLock<Mutex<Option<Arc<Mutex<DockCompositorState>>>>> =
    OnceLock::new();

/// Post-reposition visual state action applied cleanly after the Dock HWND settles atomically on
/// its target monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingDockPostAction {
    AnimatePresent { duration_ms: u32, fade_ms: u32 },
    SnapHidden { remain_hidden: bool },
}

/// Lock-free queued atomic reposition request for the singleton Dock `HWND`.
#[derive(Debug, Clone, Copy)]
struct PendingDockReposition {
    layout: ShellWindowLayout,
    preserve_zorder: bool,
    post_action: Option<PendingDockPostAction>,
}

/// Deferred next-turn DPI / `wgpu::Surface` resync applied after atomic `SetWindowPos` completes
/// and all synchronous `WM_DPICHANGED` / `WM_SIZE` messages have settled.
#[derive(Debug, Clone, Copy)]
struct PendingDockDpiSync {
    target_scale: f64,
    expected_rect_px: (i32, i32, i32, i32),
    target_size_dip: (f32, f32),
    target_monitor_width_dip: f32,
}

static PENDING_DOCK_REPOSITION: OnceLock<Mutex<Option<PendingDockReposition>>> = OnceLock::new();
static PENDING_DOCK_DPI_SYNC: OnceLock<Mutex<Option<PendingDockDpiSync>>> = OnceLock::new();

/// Executes a SINGLE atomic `SetWindowPos` applying both `(x, y)` and `(width, height)` together
/// under `shell_compositor::RepositionGuard` (`SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING`),
/// optionally re-asserting `HWND_TOPMOST` afterward when `!preserve_zorder`.
///
/// MUST ONLY be called with ZERO `Mutex` / `RwLock` / `RefCell` locks held on the calling thread.
fn atomic_set_window_rect_px_unlocked(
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
fn prepare_dock_hwnd_unlocked(hwnd: isize, layout: ShellWindowLayout) {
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
fn reassert_non_fullscreen_menubars_topmost(runtime: &ShellRuntime) {
    for (mb_hmon, mb_hwnd) in runtime.all_menubar_hwnds_with_monitors() {
        if !runtime.is_monitor_fullscreen(mb_hmon) {
            let _ = ensure_menubar_overlay_topmost_interactive(mb_hwnd);
        }
    }
}

/// Configures overlay styles and initial physical pixel bounds for a newly created MenuBar `HWND`
/// BEFORE acquiring `Mutex<MenuBarCompositorState>`.
fn prepare_menubar_hwnd_unlocked(hwnd: isize, layout: ShellWindowLayout) {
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
fn enqueue_dock_reposition(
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
fn flush_pending_dock_reposition_unlocked(runtime: &Arc<ShellRuntime>) {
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
                    PendingDockPostAction::AnimatePresent { .. } => {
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
fn flush_pending_menubar_reconfigure_unlocked(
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
static DOCK_VSYNC_HWND: AtomicIsize = AtomicIsize::new(0);
static DOCK_VSYNC_DPI_BITS: AtomicU32 = AtomicU32::new(0);
static DOCK_VSYNC_HIDDEN: AtomicBool = AtomicBool::new(false);
static DOCK_VSYNC_POPOVER_OPEN: AtomicBool = AtomicBool::new(false);
static DOCK_VSYNC_ENTER_HINT: AtomicBool = AtomicBool::new(false);

struct DockVSyncUiHandles {
    pointer_dirty: Arc<AtomicBool>,
    dock_hovered: Arc<AtomicBool>,
    hit_regions: InteractiveHitRegions,
    last_hit_rect_px: Option<RectPx>,
}

thread_local! {
    static DOCK_VSYNC_HANDLES: RefCell<Option<DockVSyncUiHandles>> = const { RefCell::new(None) };
}

#[inline]
fn reset_dock_vsync_hit_cache() {
    let _ = DOCK_VSYNC_HANDLES.try_with(|cell| {
        if let Some(h) = cell.borrow_mut().as_mut() {
            h.last_hit_rect_px = None;
        }
    });
}

#[inline]
fn publish_dock_vsync_dpi(scale: f32) {
    if scale.is_finite() && scale >= 0.5 {
        DOCK_VSYNC_DPI_BITS.store(scale.to_bits(), Ordering::Release);
    }
}

#[inline]
fn current_dock_vsync_dpi() -> f32 {
    let s = f32::from_bits(DOCK_VSYNC_DPI_BITS.load(Ordering::Acquire));
    if s.is_finite() && s >= 0.5 { s } else { 1.0 }
}

#[inline]
fn compute_effective_dock_hit_rect_px(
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
fn shell_dock_poll(s: &mut DockState, now: f64, tx: &mut Tx) -> bool {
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
fn shell_dock_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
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
struct DockCompositorState {
    // Declare OLE drop guard before `window_handle` so `RevokeDragDrop` runs while the HWND is live.
    ole_drop_guard: Option<OleDropTargetGuard>,
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    window_pos_px: (i32, i32),
    window_size_px: (i32, i32),
    auto_hidden: bool,
    fullscreen_hidden: bool,
    reduce_transparency: bool,
    hit_regions: InteractiveHitRegions,
    runtime: Option<Weak<ShellRuntime>>,
    subclass: Option<ClickThroughSubclass>,
    pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    backdrop: Option<HostBackdropController>,
    latest_bounds: Option<DockBoundsDip>,
    latest_hit_rect: Option<DockBoundsDip>,
    last_hit_rect_px: Option<RectPx>,
    warned_squircle_fallback: bool,
}

impl DockCompositorState {
    fn new() -> Self {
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
            warned_squircle_fallback: false,
        }
    }

    fn bind_runtime(&mut self, runtime: &Arc<ShellRuntime>) {
        self.hit_regions = runtime.dock_hit_regions.clone();
        self.runtime = Some(Arc::downgrade(runtime));
    }

    fn sync_vsync_hidden_flag(&self) {
        DOCK_VSYNC_HIDDEN.store(
            self.auto_hidden || self.fullscreen_hidden,
            Ordering::Release,
        );
    }

    fn set_auto_hidden(&mut self, hidden: bool) {
        self.set_auto_hidden_with_topmost(hidden, true);
    }

    fn set_auto_hidden_with_topmost(&mut self, hidden: bool, allow_topmost: bool) {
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
    fn is_fullscreen_hidden(&self) -> bool {
        self.fullscreen_hidden
    }

    fn set_fullscreen_hidden(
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
    fn sync_presented_frame(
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
                    let _ = backdrop.update_region(region, scale);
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
                if let Err(err) = backdrop.update_region(region, scale) {
                    eprintln!("[shell-app] Dock HostBackdrop update_region failed: {err}");
                } else if bounds.radius > 0.0
                    && !backdrop.uses_squircle_clip()
                    && !self.warned_squircle_fallback
                {
                    self.warned_squircle_fallback = true;
                    eprintln!(
                        "[shell-app] warning: Dock HostBackdrop fell back from continuous n=4.0 squircle clip"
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
    fn record_bounds_from_callback(&mut self, bounds: DockBoundsDip) {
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

    fn apply_bounds(&mut self, bounds: DockBoundsDip) {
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
    fn latest_horizontal_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        self.latest_bounds
            .map_or((fallback.x, fallback.x + fallback.width), |b| {
                (b.x, b.x + b.width)
            })
    }

    #[allow(dead_code)]
    fn hit_contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        let client_x = screen_x - self.window_pos_px.0;
        let client_y = screen_y - self.window_pos_px.1;
        self.hit_regions.contains_point(client_x, client_y)
    }

    /// Updates cached Dock compositor geometry metadata prior to a lock-free atomic `SetWindowPos`.
    /// NEVER invokes `SetWindowPos` while `&mut self` (`Mutex<DockCompositorState>`) is locked.
    fn apply_layout_metadata_only(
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

    fn post_state_updated(&self) -> bool {
        self.subclass
            .as_ref()
            .is_some_and(ClickThroughSubclass::post_state_updated)
    }

    fn set_anim_timer_active(&self, active: bool) {
        if let Some(ref sub) = self.subclass {
            sub.set_anim_timer_active(active);
        }
    }

    fn attach_hwnd(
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
fn execute_dock_app_click(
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
    let mods_raw = current_pointer_modifiers();
    let win_down = unsafe {
        GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
    };
    let modifiers = DockModifiers {
        alt: mods_raw.alt,
        ctrl: mods_raw.ctrl,
        win: win_down,
        shift: mods_raw.shift,
    };
    let Some((_slot_idx, input)) = rt_click.build_dock_click_input_with_press_snapshot(
        app_id,
        modifiers,
        press_snapshot.as_ref(),
    ) else {
        return;
    };
    let action = decide_dock_click(&input);
    let should_bounce = matches!(
        action,
        DockClickAction::LaunchApp {
            should_bounce: true,
            ..
        } | DockClickAction::ReopenEmptyRunningApp {
            should_bounce: true,
            ..
        }
    );
    if should_bounce && !input.is_foreground_app {
        let bounce_app_id = input.app_id.clone();
        rt_click.mark_app_launch_bouncing(&bounce_app_id, true);
        let id_local = bounce_app_id.clone();
        dock_handle.update(move |state, _| {
            if let Some(live_idx) = state.find_live_app_index(&id_local) {
                state.trigger_launch_bounce(live_idx);
            }
        });
        wake_surface();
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
    if matches!(action, DockClickAction::LaunchApp { .. })
        && let Some(aumid) =
            crate::state::resolve_uwp_aumid(None, relaunch_path.as_deref())
    {
        let aumid_log = aumid.clone();
        crate::os_services::activate_application_async(
            aumid,
            Some(Box::new(move |res| {
                if let Err(err) = res {
                    eprintln!("[shell-app] Dock activate_application('{aumid_log}') failed: {err}");
                }
            })),
        );
        return;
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

/// Computes the `0.5` physical-pixel inset [`BackdropRegion`] for a Dock pill clipped strictly
/// within `[0.0 .. window_h_dip]` so neither DirectComposition `HostBackdrop` nor Rune's DX12
/// swapchain can EVER protrude `1 px` below `mon.rc_monitor.bottom` during retraction.
#[inline]
fn dock_backdrop_region(
    bounds: DockBoundsDip,
    window_h_dip: f32,
    dpi_scale: f32,
) -> Option<BackdropRegion> {
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let inset_dip = 0.5 / scale;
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
fn keep_open_popover_above_dock(runtime: &ShellRuntime) {
    if runtime.is_popover_open() {
        let pop_hwnd = runtime.popover_hwnd();
        if pop_hwnd != 0 {
            let _ = ensure_shell_overlay_topmost(pop_hwnd);
        }
    }
}

fn menubar_trigger_to_session(
    trigger: MenuBarPopoverTrigger,
) -> Option<(MenuBarPopoverTrigger, MenuSessionTrigger)> {
    let fsm_trig = match trigger.kind() {
        MenuBarTriggerKind::AppleMenu => MenuSessionTrigger::Apple,
        MenuBarTriggerKind::WindowMenu => MenuSessionTrigger::Window,
        MenuBarTriggerKind::WorkspaceMenu => MenuSessionTrigger::Workspace,
        MenuBarTriggerKind::Network => MenuSessionTrigger::Network,
        MenuBarTriggerKind::ControlCenter => MenuSessionTrigger::ControlCenter,
        MenuBarTriggerKind::Clock => MenuSessionTrigger::NotificationCenter,
    };
    Some((trigger, fsm_trig))
}

fn trigger_rects_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    kind: MenuBarTriggerKind,
) -> Vec<[f32; 4]> {
    let rects = menubar_trigger_rects_dip_for_monitor(monitor_id, kind, f32::NAN);
    if rects.is_empty() && is_primary {
        menubar_trigger_rects_dip(kind, f32::NAN)
    } else {
        rects
    }
}

fn hit_test_trigger_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> Option<MenuBarPopoverTrigger> {
    hit_test_menubar_trigger_dip_for_monitor(monitor_id, x_dip, y_dip).or_else(|| {
        if is_primary {
            hit_test_menubar_trigger_dip(x_dip, y_dip)
        } else {
            None
        }
    })
}

fn sync_menubar_title_capture_regions_for_monitor(
    regions: &InteractiveHitRegions,
    monitor_id: isize,
    is_primary: bool,
    scale: f32,
) {
    let mut rects = Vec::with_capacity(7);
    for kind in [
        MenuBarTriggerKind::AppleMenu,
        MenuBarTriggerKind::WindowMenu,
        MenuBarTriggerKind::WorkspaceMenu,
        MenuBarTriggerKind::Network,
        MenuBarTriggerKind::ControlCenter,
    ] {
        for r in trigger_rects_for_monitor(monitor_id, is_primary, kind) {
            rects.push(RectPx::from_dip(r[0], r[1], r[2], r[3], scale));
        }
    }
    regions.set_regions(&rects);
}

fn is_cursor_inside_menubar_volume_dip_for_monitor(
    monitor_id: isize,
    is_primary: bool,
    x_dip: f32,
    y_dip: f32,
) -> bool {
    if !(0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip) {
        return false;
    }
    let cc_rects =
        trigger_rects_for_monitor(monitor_id, is_primary, MenuBarTriggerKind::ControlCenter);
    if let Some(vol_r) = cc_rects.first() {
        return x_dip >= vol_r[0]
            && x_dip <= vol_r[0] + vol_r[2]
            && y_dip >= vol_r[1]
            && y_dip <= vol_r[1] + vol_r[3];
    }
    false
}

/// Live Win32 compositor attachment for one `MenuBar` window (primary or secondary monitor,
/// fixed `28 DIP` height).
struct MenuBarCompositorState {
    monitor_id: isize,
    is_primary: bool,
    layout_slot: Arc<RwLock<ShellWindowLayout>>,
    pending_reconfigure: Arc<Mutex<Option<ShellWindowLayout>>>,
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    size_dip: (f32, f32),
    backdrop_mode: MenuBarBackdropMode,
    reduce_transparency: bool,
    fullscreen_hidden: bool,
    backdrop_visible_applied: bool,
    capture_regions: InteractiveHitRegions,
    surface_subclass: Option<MenuSurfaceSubclass>,
    pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    backdrop: Option<HostBackdropController>,
}

impl MenuBarCompositorState {
    fn new() -> Self {
        Self::new_for_monitor(0, true, compute_shell_layout((0, 0), (1920, 1080), 1.0))
    }

    fn new_for_monitor(monitor_id: isize, is_primary: bool, layout: ShellWindowLayout) -> Self {
        Self {
            monitor_id,
            is_primary,
            layout_slot: Arc::new(RwLock::new(layout)),
            pending_reconfigure: Arc::new(Mutex::new(None)),
            window_handle: None,
            hwnd: 0,
            dpi_scale: layout.scale.max(0.5) as f32,
            size_dip: layout.menubar_size_dip,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            reduce_transparency: false,
            fullscreen_hidden: false,
            backdrop_visible_applied: false,
            capture_regions: InteractiveHitRegions::new(),
            surface_subclass: None,
            pending_dpi_slot: None,
            backdrop: None,
        }
    }

    fn with_initial_appearance(
        mut self,
        backdrop_mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) -> Self {
        self.backdrop_mode = backdrop_mode;
        self.reduce_transparency = reduce_transparency;
        self
    }

    fn desired_backdrop_region(&self) -> Option<(BackdropRegion, f32)> {
        if self.fullscreen_hidden
            || self.reduce_transparency
            || self.backdrop_mode == MenuBarBackdropMode::TahoeTransparent
        {
            return None;
        }
        if self.size_dip.0 > 0.0 && self.size_dip.1 > 0.0 {
            Some((
                BackdropRegion::new(0.0, 0.0, self.size_dip.0, self.size_dip.1, 0.0),
                self.dpi_scale.max(0.5),
            ))
        } else {
            None
        }
    }

    fn reconcile_backdrop_visibility(&mut self, force_update: bool) {
        let desired = self.desired_backdrop_region();
        if let Some(backdrop) = self.backdrop.as_mut() {
            match desired {
                Some((region, scale)) => {
                    if force_update || !self.backdrop_visible_applied {
                        match backdrop.update_region(region, scale) {
                            Ok(()) => self.backdrop_visible_applied = true,
                            Err(err) => eprintln!(
                                "[shell-app] MenuBar HostBackdrop update_region failed: {err}"
                            ),
                        }
                    }
                }
                None => {
                    if force_update || self.backdrop_visible_applied {
                        let _ = backdrop.hide();
                        self.backdrop_visible_applied = false;
                    }
                }
            }
        } else {
            self.backdrop_visible_applied = false;
        }
    }

    fn current_monitor_context(&self, runtime: &ShellRuntime) -> PopoverMonitorContext {
        let lay = *self.layout_slot.read().unwrap_or_else(|e| e.into_inner());
        let metrics = MonitorMetrics::from_raw(
            lay.monitor_origin.0,
            lay.monitor_origin.1,
            lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
            lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            (lay.scale * 96.0).round().max(48.0) as u32,
        );
        let eff_id = if self.is_primary {
            let pid = runtime.primary_monitor_id();
            if pid != 0 { pid } else { self.monitor_id }
        } else {
            self.monitor_id
        };
        PopoverMonitorContext::for_menubar(eff_id, metrics, lay, self.hwnd)
    }

    /// Synchronizes the DirectComposition `HostBackdrop` visual strictly after Rune presents a
    /// frame with `(mode, reduce_transparency)`, preventing dual-slot DWM desynchronization and
    /// ensuring secondary MenuBars never get stuck with a hidden `HostBackdrop` in `FrostedBar`.
    fn sync_presented_backdrop_mode(
        &mut self,
        mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) {
        let mode_changed =
            self.backdrop_mode != mode || self.reduce_transparency != reduce_transparency;
        self.backdrop_mode = mode;
        self.reduce_transparency = reduce_transparency;
        if self.fullscreen_hidden {
            return;
        }
        let want_backdrop =
            !reduce_transparency && mode != MenuBarBackdropMode::TahoeTransparent;
        if !mode_changed && self.backdrop_visible_applied == want_backdrop {
            return;
        }
        self.reconcile_backdrop_visibility(mode_changed);
    }

    fn begin_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if self.hwnd == 0 {
            return;
        }
        if let Some(backdrop) = self.backdrop.as_mut() {
            let _ = backdrop.hide();
        }
    }

    fn finish_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(true);
        }
        if self.hwnd == 0 {
            return;
        }
        if let Err(err) =
            set_menubar_fullscreen_hidden(self.hwnd, true, self.backdrop.as_mut(), None)
        {
            eprintln!("[shell-app] MenuBar finish_fullscreen_hide failed: {err}");
        }
    }

    fn begin_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(false);
        }
        if self.hwnd == 0 {
            return;
        }
        let restore_region = self.desired_backdrop_region();
        match set_menubar_fullscreen_hidden(
            self.hwnd,
            false,
            self.backdrop.as_mut(),
            restore_region,
        ) {
            Ok(()) => {
                self.backdrop_visible_applied = restore_region.is_some() && self.backdrop.is_some();
            }
            Err(err) => {
                eprintln!("[shell-app] MenuBar begin_fullscreen_show failed: {err}");
            }
        }
    }

    fn finish_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        self.apply_geometry(self.size_dip.0, self.size_dip.1, self.dpi_scale);
        if self.hwnd != 0 {
            let _ = ensure_menubar_overlay_topmost_interactive(self.hwnd);
        }
    }

    fn apply_geometry(&mut self, width_dip: f32, height_dip: f32, scale: f32) {
        self.size_dip = (width_dip, height_dip);
        self.dpi_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else if self.hwnd != 0 {
            get_hwnd_dpi_scale(self.hwnd)
        } else {
            1.0
        };
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            self.monitor_id,
            self.is_primary,
            self.dpi_scale,
        );
        // Always lock `MenuSurfaceSubclass` interactive hit rect to pure local client coordinates
        // `(0, 0, client_w, client_h)` — NEVER carrying negative X or positive Y monitor origin!
        if width_dip > 0.0 && height_dip > 0.0 {
            let client_w_px = (width_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            let client_h_px = (height_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            if let Some(ref sub) = self.surface_subclass {
                sub.set_interactive_client_rect(Some(menubar_interactive_client_rect_px((
                    client_w_px,
                    client_h_px,
                ))));
            }
        }
        if self.fullscreen_hidden {
            return;
        }
        self.reconcile_backdrop_visibility(true);
    }

    /// Enqueues an unlocked atomic MenuBar reposition/DPI resync to execute on the next top-level
    /// `WM_APP_STATE_UPDATED` pump tick (NEVER invokes `SetWindowPos` while locked!).
    fn enqueue_reconfigure_layout(&mut self, layout: ShellWindowLayout) {
        *self.layout_slot.write().unwrap_or_else(|e| e.into_inner()) = layout;
        if self.hwnd == 0 {
            return;
        }
        *self
            .pending_reconfigure
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(layout);
        let _ = self.post_state_updated();
    }

    fn post_state_updated(&self) -> bool {
        self.surface_subclass
            .as_ref()
            .is_some_and(MenuSurfaceSubclass::post_state_updated)
    }

    fn begin_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            let _ = sub.begin_drag_capture();
        }
    }

    fn end_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.end_drag_capture();
        }
    }

    fn detach_hwnd(&mut self, runtime: &ShellRuntime) {
        let old_hwnd = self.hwnd;
        self.pending_dpi_slot = None;
        self.surface_subclass = None;
        self.backdrop = None;
        self.window_handle = None;
        self.hwnd = 0;
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        monitor_id: isize,
        layout: ShellWindowLayout,
        menubar_app_handle: rune::AppHandle<MenuBarState>,
        on_display_change: Arc<dyn Fn(DisplayChangeKind) + Send + Sync>,
        hover_session: &Arc<Mutex<TrayHoverSessionState>>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        spotlight: &Arc<Mutex<SpotlightController>>,
        volume_hud: &Arc<Mutex<VolumeHudController>>,
    ) {
        if monitor_id != 0 {
            self.monitor_id = monitor_id;
        }
        *self.layout_slot.write().unwrap_or_else(|e| e.into_inner()) = layout;
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        // NOTE: `configure_menubar_overlay_window` and initial `position_window_px` were already
        // executed OUTSIDE `Mutex<MenuBarCompositorState>` by `prepare_menubar_hwnd_unlocked`.
        let click_logger = is_debug_log_enabled().then(|| {
            Arc::new(|msg: u32, x: i32, y: i32| {
                log_info(format!("menubar click msg=0x{msg:x} client=({x}, {y})"));
            }) as Arc<dyn Fn(u32, i32, i32) + Send + Sync>
        });
        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        let eff_mon_init = if self.is_primary {
            let pid = runtime.primary_monitor_id();
            if pid != 0 { pid } else { self.monitor_id }
        } else {
            self.monitor_id
        };
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            eff_mon_init,
            self.is_primary,
            scale,
        );

        let rt_weak = Arc::downgrade(runtime);
        let pop_weak = Arc::downgrade(popovers);
        let sp_weak = Arc::downgrade(spotlight);
        let hud_weak = Arc::downgrade(volume_hud);
        let hover_weak = Arc::downgrade(hover_session);
        let cap_regions = self.capture_regions.clone();
        let layout_slot_ev = Arc::clone(&self.layout_slot);
        let pending_reconf_ev = Arc::clone(&self.pending_reconfigure);
        let fixed_mon_id = self.monitor_id;
        let is_primary = self.is_primary;
        let mb_handle_ev = menubar_app_handle;
        let event_hook: shell_compositor::MenuSurfaceEventHook = Arc::new(move |ev| {
            let (Some(rt_ev), Some(pop_ev), Some(sp_ev), Some(hud_ev)) = (
                rt_weak.upgrade(),
                pop_weak.upgrade(),
                sp_weak.upgrade(),
                hud_weak.upgrade(),
            ) else {
                return;
            };
            let eff_mon_id = if is_primary {
                let pid = rt_ev.primary_monitor_id();
                if pid != 0 { pid } else { fixed_mon_id }
            } else {
                fixed_mon_id
            };
            let current_menubar_ctx = || {
                let lay = *layout_slot_ev.read().unwrap_or_else(|e| e.into_inner());
                let metrics = MonitorMetrics::from_raw(
                    lay.monitor_origin.0,
                    lay.monitor_origin.1,
                    lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
                    lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
                    (lay.scale * 96.0).round().max(48.0) as u32,
                );
                PopoverMonitorContext::for_menubar(eff_mon_id, metrics, lay, hwnd)
            };
            let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
            match ev {
                MenuSurfaceEvent::AltKeyChanged { alt_down } => {
                    rt_ev.set_option_alt_held(alt_down);
                }
                MenuSurfaceEvent::SettingChange(ev) => {
                    if ev.affects_window_animations() {
                        rt_ev.sync_os_animation_settings(
                            query_system_reduce_motion(),
                            query_system_min_animate(),
                        );
                    }
                    if ev.affects_reduce_transparency() {
                        let _ = rt_ev.refresh_personalize_from_os();
                    }
                    let affects_wallpaper = ev.action == SPI_SETDESKWALLPAPER.0
                        || ev.area.as_deref().is_some_and(|a| {
                            a.eq_ignore_ascii_case("wallpaper")
                                || a.eq_ignore_ascii_case("desktop")
                        });
                    if affects_wallpaper {
                        let rt_wp = Arc::clone(&rt_ev);
                        crate::os_services::thread_pool::submit_mta(move || {
                            let _ = rt_wp.sample_wallpaper_dot_contrast();
                        });
                    }
                }
                MenuSurfaceEvent::MouseDown {
                    msg: msg @ (0x0201 | 0x0203 | 0x0204 | 0x0207),
                    client_x,
                    client_y,
                    modifiers,
                    ..
                } => {
                    if let Some(hover_ev) = hover_weak.upgrade() {
                        lock_tray_hover_on_mouse_down(&hover_ev, &rt_ev, &pop_ev);
                    } else {
                        hard_hide_tray_tooltip_bubble(&rt_ev, &pop_ev);
                        rt_ev.broadcast_to_all_menubars_if(|state| {
                            let _ = state.on_tray_mouse_button_down();
                            false
                        });
                    }
                    if !matches!(msg, 0x0201 | 0x0203) {
                        return;
                    }
                    rt_ev.set_active_focus_monitor(eff_mon_id);
                    let alt_down = modifiers.alt || is_alt_key_down();
                    rt_ev.set_option_alt_held(alt_down);
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    let x_dip = client_x as f32 / eff_scale;
                    let y_dip = client_y as f32 / eff_scale;
                    let mb_ctx = current_menubar_ctx();
                    match hit_test_trigger_for_monitor(eff_mon_id, is_primary, x_dip, y_dip) {
                        Some(MenuBarPopoverTrigger::Clock { .. }) if alt_down => {
                            let _ = rt_ev.toggle_do_not_disturb();
                            if rt_ev.is_notification_center_open()
                                && let Ok(mut p) = pop_ev.lock()
                            {
                                p.refresh_open_notification_center_in_place(&rt_ev, &pop_ev);
                            }
                        }
                        Some(trig) => {
                            if let Some((_, fsm_trig)) = menubar_trigger_to_session(trig) {
                                let action = rt_ev.handle_menu_session(
                                    MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig },
                                );
                                match action {
                                    MenuSessionAction::OpenPopover { .. } => {
                                        handle_menubar_trigger_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                            &sp_ev,
                                        );
                                    }
                                    MenuSessionAction::SwitchPopover { .. } => {
                                        switch_menubar_menu_in_place_on_monitor(
                                            trig,
                                            Some(mb_ctx),
                                            &rt_ev,
                                            &pop_ev,
                                        );
                                    }
                                    MenuSessionAction::ClosePopover => {
                                        if let Ok(mut p) = pop_ev.lock() {
                                            p.close(&rt_ev);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None => {
                            if matches!(
                                rt_ev.handle_menu_session(MenuSessionEvent::PressMenuBarNonTrigger),
                                MenuSessionAction::ClosePopover
                            ) && let Ok(mut p) = pop_ev.lock()
                            {
                                p.close(&rt_ev);
                            }
                        }
                    }
                }
                MenuSurfaceEvent::MouseMove {
                    client_x,
                    client_y,
                    screen_x,
                    screen_y,
                    left_button_down,
                    ..
                } => {
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    let mb_ctx = current_menubar_ctx();
                    if left_button_down {
                        if rt_ev.menu_session_active_drag().is_some() {
                            return;
                        }
                        let pop_hwnd = rt_ev.popover_hwnd();
                        let pop_card_rect =
                            pop_ev.lock().ok().and_then(|p| p.active_card_rect_px());
                        match hit_test_menubar_and_popover_with_card_px(
                            screen_x,
                            screen_y,
                            hwnd,
                            pop_hwnd,
                            pop_card_rect,
                        ) {
                            MenuDragTarget::MenuBar { client_dip, .. } => {
                                let fsm_opt = hit_test_trigger_for_monitor(
                                    eff_mon_id,
                                    is_primary,
                                    client_dip.0,
                                    client_dip.1,
                                )
                                .and_then(menubar_trigger_to_session);
                                if let Some((ui_trig, fsm_t)) = fsm_opt
                                    && matches!(
                                        rt_ev.handle_menu_session(
                                            MenuSessionEvent::MoveOverMenuBarTrigger {
                                                trigger: Some(fsm_t),
                                            },
                                        ),
                                        MenuSessionAction::SwitchPopover { .. }
                                    )
                                {
                                    switch_menubar_menu_in_place_on_monitor(
                                        ui_trig,
                                        Some(mb_ctx),
                                        &rt_ev,
                                        &pop_ev,
                                    );
                                }
                                rt_ev.popover_handle.update(|st, _| {
                                    let _ = st.set_drag_hover_point(None);
                                });
                            }
                            MenuDragTarget::Popover { client_dip, .. } => {
                                let in_card = pop_ev.lock().ok().is_some_and(|p| {
                                    p.is_window_point_in_card_dip(client_dip.0, client_dip.1)
                                });
                                if in_card {
                                    let _ = rt_ev
                                        .handle_menu_session(MenuSessionEvent::EnterPopoverContent);
                                    rt_ev.popover_handle.update(move |st, _| {
                                        let _ = st.set_drag_hover_point(Some(client_dip));
                                    });
                                } else {
                                    rt_ev.popover_handle.update(|st, _| {
                                        let _ = st.set_drag_hover_point(None);
                                    });
                                }
                            }
                            MenuDragTarget::Outside => {
                                rt_ev.popover_handle.update(|st, _| {
                                    let _ = st.set_drag_hover_point(None);
                                });
                            }
                        }
                    } else if rt_ev.active_menu_session_trigger().is_some()
                        && rt_ev.menu_session_active_drag().is_none()
                    {
                        let x_dip = client_x as f32 / eff_scale;
                        let y_dip = client_y as f32 / eff_scale;
                        if let Some((ui_trig, fsm_t)) =
                            hit_test_trigger_for_monitor(eff_mon_id, is_primary, x_dip, y_dip)
                                .and_then(menubar_trigger_to_session)
                            && matches!(
                                rt_ev.handle_menu_session(
                                    MenuSessionEvent::MoveOverMenuBarTrigger {
                                        trigger: Some(fsm_t),
                                    },
                                ),
                                MenuSessionAction::SwitchPopover { .. }
                            )
                        {
                            switch_menubar_menu_in_place_on_monitor(
                                ui_trig,
                                Some(mb_ctx),
                                &rt_ev,
                                &pop_ev,
                            );
                        }
                    }
                }
                MenuSurfaceEvent::MouseUp {
                    msg: 0x0202,
                    screen_x,
                    screen_y,
                    ..
                } => {
                    if rt_ev.menu_session_active_drag().is_some()
                        || rt_ev.menu_session_state() == MenuSessionState::Idle
                    {
                        return;
                    }
                    let pop_hwnd = rt_ev.popover_hwnd();
                    let pop_card_rect = pop_ev.lock().ok().and_then(|p| p.active_card_rect_px());
                    let alt_held = rt_ev.is_option_alt_held();
                    let (on_menubar_trigger, in_menubar, popover_hit, pop_dip) =
                        match hit_test_menubar_and_popover_with_card_px(
                            screen_x,
                            screen_y,
                            hwnd,
                            pop_hwnd,
                            pop_card_rect,
                        ) {
                            MenuDragTarget::MenuBar { client_dip, .. } => {
                                let on_trig = hit_test_trigger_for_monitor(
                                    eff_mon_id,
                                    is_primary,
                                    client_dip.0,
                                    client_dip.1,
                                )
                                .and_then(menubar_trigger_to_session)
                                .map(|(_, t)| t);
                                (on_trig, true, None, None)
                            }
                            MenuDragTarget::Popover { client_dip, .. } => {
                                let pop_hit = pop_ev.lock().ok().map(|p| {
                                    if let Some(hit) =
                                        p.hit_test_active_menu(client_dip.0, client_dip.1, alt_held)
                                    {
                                        if hit.enabled {
                                            PopoverReleaseHit::EnabledMenuItem { item_id: hit.id }
                                        } else {
                                            PopoverReleaseHit::DisabledOrStaticArea
                                        }
                                    } else if p.is_window_point_in_card_dip(
                                        client_dip.0,
                                        client_dip.1,
                                    ) {
                                        PopoverReleaseHit::DisabledOrStaticArea
                                    } else {
                                        PopoverReleaseHit::OutsideCard
                                    }
                                });
                                (None, false, pop_hit, Some(client_dip))
                            }
                            MenuDragTarget::Outside => {
                                (None, false, Some(PopoverReleaseHit::OutsideCard), None)
                            }
                        };
                    let action = rt_ev.handle_menu_session(MenuSessionEvent::ReleasePointer {
                        on_menubar_trigger,
                        in_menubar,
                        popover_hit,
                    });
                    match action {
                        MenuSessionAction::SettleSticky { .. } => {
                            if let Ok(p) = pop_ev.lock() {
                                p.sync_dismiss_guard_paused(&rt_ev);
                            }
                        }
                        MenuSessionAction::ExecuteMenuItem { .. } => {
                            if let Some(pt) = pop_dip
                                && let Ok(p) = pop_ev.lock()
                                && let Some(hit) = p.hit_test_active_menu(pt.0, pt.1, alt_held)
                            {
                                rt_ev.popover_handle.update(move |st, tx| {
                                    if st.execute_menu_hit_with_flash(&hit) {
                                        tx.wake_after(Duration::from_millis(8));
                                    }
                                });
                            }
                        }
                        MenuSessionAction::ClosePopover => {
                            if let Ok(mut p) = pop_ev.lock() {
                                p.close(&rt_ev);
                            }
                        }
                        _ => {}
                    }
                }
                MenuSurfaceEvent::CaptureChanged => {
                    if matches!(
                        rt_ev.menu_session_state(),
                        MenuSessionState::OpeningPress { .. } | MenuSessionState::ClosingPress
                    ) && let Ok(mut p) = pop_ev.lock()
                    {
                        p.close(&rt_ev);
                    }
                    mb_handle_ev.update_if(|state, tx| {
                        if state.is_tray_press_or_drag_active() {
                            state.cancel_tray_drag(tx.clock())
                        } else {
                            false
                        }
                    });
                }
                MenuSurfaceEvent::MouseLeave => {
                    hide_tray_tooltip_bubble(&rt_ev, &pop_ev);
                    mb_handle_ev.update_if(|state, _| {
                        let mut cleared = false;
                        if state.tray_tooltip.hovered().is_some()
                            || state.tray_tooltip.tooltip_visible()
                        {
                            let _ = state.tray_tooltip.leave_zone();
                            if let Some(ref move_cb) = state.callbacks.on_tray_pointer_move {
                                move_cb(None);
                            }
                            if let Some(ref hover_cb) = state.callbacks.on_tray_hover {
                                hover_cb(None);
                            }
                            cleared = true;
                        }
                        cleared
                    });
                }
                MenuSurfaceEvent::StateUpdated => {
                    flush_pending_menubar_reconfigure_unlocked(
                        is_primary,
                        eff_mon_id,
                        &pending_reconf_ev,
                    );
                    sync_menubar_title_capture_regions_for_monitor(
                        &cap_regions,
                        eff_mon_id,
                        is_primary,
                        eff_scale,
                    );
                    mb_handle_ev.wake();
                }
                MenuSurfaceEvent::MouseWheel {
                    delta,
                    client_x,
                    client_y,
                    ..
                } => {
                    let x_dip = client_x as f32 / eff_scale;
                    let y_dip = client_y as f32 / eff_scale;
                    let menubar_w = layout_slot_ev
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .menubar_size_dip
                        .0;
                    if x_dip >= menubar_w * 0.5
                        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&y_dip)
                        && !is_cursor_inside_menubar_volume_dip_for_monitor(
                            eff_mon_id,
                            is_primary,
                            x_dip,
                            y_dip,
                        )
                    {
                        let notches = (f32::from(delta) / 120.0).round() as i32;
                        let step_pct = (notches * 4).clamp(-20, 20) as i8;
                        if step_pct != 0 {
                            let (applied, desired_muted) = rt_ev.apply_user_volume_delta(step_pct);
                            if !rt_ev.is_control_center_open()
                                && let Ok(mut hud) = hud_ev.lock()
                            {
                                hud.show(applied, desired_muted, &rt_ev, monotonic_now_ms());
                            }
                        }
                    }
                }
                _ => {}
            }
        });

        match MenuSurfaceSubclass::install_with_events(
            hwnd,
            false,
            click_logger,
            Some(on_display_change),
            Some(event_hook),
        ) {
            Ok(sub) => {
                sub.set_capture_on_left_down(true);
                sub.set_capture_hit_regions(Some(self.capture_regions.clone()));
                sub.set_menubar_full_client_hit_test(true);
                sub.set_interactive_client_rect(Some(layout.menubar_interactive_client_rect_px()));
                if self.is_primary && !runtime.is_headless {
                    if !sub.enable_raw_mouse_input() {
                        eprintln!("[shell-app] MenuBar enable_raw_mouse_input failed");
                    } else {
                        runtime.set_raw_mouse_dy_handle(Some(sub.raw_mouse_dy_handle()));
                        runtime.set_raw_mouse_abs_handle(Some(sub.raw_mouse_is_absolute_handle()));
                    }
                }
                self.pending_dpi_slot = Some(sub.pending_dpi_slot());
                self.surface_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] MenuBar MenuSurfaceSubclass failed: {err}"),
        }
        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        self.dpi_scale = scale;
        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::dock_and_menubar()) {
            Ok(controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: MenuBar HostBackdrop fell back to raw HostBackdropBrush (no D2D1 effect)"
                    );
                }
                self.backdrop = Some(controller);
                let (w, h) = if self.size_dip.0 > 0.0 {
                    self.size_dip
                } else {
                    layout.menubar_size_dip
                };
                self.apply_geometry(w, h, scale);
            }
            Err(err) => eprintln!("[shell-app] MenuBar HostBackdropController failed: {err}"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TrayHoverWinEventSignal {
    generation: u64,
    event: u32,
}

#[derive(Clone)]
struct ActiveTrayHoverContext {
    entry: TrayIconEntry,
    stable_key: TrayStableKey,
    owner_pid: u32,
    owner_hwnd: isize,
    tree_pids: HashSet<u32>,
    supports_nin_popup: bool,
    baseline_hwnds: HashSet<isize>,
    baseline_ready: bool,
    menubar_rect_px: ScreenRectPx,
    icon_rect_px: ScreenRectPx,
    dpi_scale: f32,
    anchor_x_dip: f32,
    anchor_pt_phys: (i32, i32),
}

#[derive(Default)]
struct TrayHoverSessionState {
    active: Option<ActiveTrayHoverContext>,
    generation: u64,
    detector: ExternalTrayPopupDetector,
    suppressed_for_current_hover: bool,
    suppressed_by_click: bool,
    hover_open_sent: bool,
    hover_guard_armed: bool,
    leaving: bool,
    winevent_tx: Option<std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>>,
}

/// Immediately locks the active tray hover cycle on any MenuBar mouse button down
/// (`WM_LBUTTONDOWN` / `WM_LBUTTONDBLCLK` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN`), marks the
/// detector clicked (so click-opened menus never pollute `known_custom_flyout_icons`), syncs
/// `MenuBarState::on_tray_mouse_button_down()`, and `0 ms` hard-hides any visible tray tooltip.
fn lock_tray_hover_on_mouse_down(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        sess.detector.mark_clicked();
        if sess.active.is_some() {
            sess.suppressed_for_current_hover = true;
            sess.suppressed_by_click = true;
            sess.leaving = false;
            set_tray_hover_winevent_watch(0, 0, None);
        }
    }
    hard_hide_tray_tooltip_bubble(runtime, popovers);
    runtime.broadcast_to_all_menubars_if(|state| {
        let _ = state.on_tray_mouse_button_down();
        false
    });
}

/// Returns `true` strictly when `cursor_px` lies at or below `menubar_rect_px.bottom` AND inside
/// an active external tray popup rectangle (expanded by `margin_px` for downward seam traversal).
///
/// Enforcing `cursor_px.1 >= menubar_rect_px.bottom` ensures a flyout flush with the MenuBar
/// bottom edge (`popup.top == menubar.bottom`) never bleeds `margin_px` upward into the MenuBar
/// strip to suppress `NIN_POPUPCLOSE` during horizontal glides across the top bar.
#[inline]
fn is_cursor_inside_tray_popup_below_menubar(
    detector: &ExternalTrayPopupDetector,
    cursor_px: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    margin_px: i32,
) -> bool {
    cursor_px.1 >= menubar_rect_px.bottom
        && detector.is_cursor_inside_active_popup_with_margin(cursor_px, margin_px)
}

#[allow(clippy::too_many_arguments)]
fn resolve_tray_icon_rect_px(
    tray_id: &str,
    anchor_x_dip: f32,
    is_primary: bool,
    layout: ShellWindowLayout,
    scale: f32,
    menubar_rect_px: ScreenRectPx,
    local_rects: &RwLock<HashMap<String, ScreenRectPx>>,
    runtime: &ShellRuntime,
) -> ScreenRectPx {
    let stored = local_rects
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(tray_id)
        .copied()
        .or_else(|| {
            if is_primary {
                runtime
                    .tray_screen_rects
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .items
                    .get(tray_id)
                    .copied()
            } else {
                None
            }
        });
    stored.filter(|r| !r.is_empty()).unwrap_or_else(|| {
        let half_w = (MENUBAR_TRAY_ITEM_W_DIP * 0.5 * scale).round() as i32;
        let cx = layout.menubar_pos_px.0 + (anchor_x_dip * scale).round() as i32;
        ScreenRectPx::new(
            cx - half_w,
            menubar_rect_px.top,
            cx + half_w,
            menubar_rect_px.bottom,
        )
    })
}

fn ensure_tray_hover_winevent_worker(
    sess: &mut TrayHoverSessionState,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) -> std::sync::mpsc::SyncSender<TrayHoverWinEventSignal> {
    if let Some(ref tx) = sess.winevent_tx {
        return tx.clone();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<TrayHoverWinEventSignal>(64);
    let sess_weak = Arc::downgrade(hover_session);
    let rt_weak = Arc::downgrade(runtime);
    let pop_weak = Arc::downgrade(popovers);
    let _ = thread::Builder::new()
        .name("shell-tray-hover-winevent-preempt".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut latest = first;
                let mut saw_menu_popup_start = first.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                while let Ok(next) = rx.try_recv() {
                    if next.generation != latest.generation {
                        latest = next;
                        saw_menu_popup_start = next.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                    } else {
                        saw_menu_popup_start |= next.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                        latest = next;
                    }
                }
                let (Some(sess_arc), Some(rt), Some(pop)) =
                    (sess_weak.upgrade(), rt_weak.upgrade(), pop_weak.upgrade())
                else {
                    break;
                };
                handle_tray_hover_winevent_signal(
                    latest.generation,
                    saw_menu_popup_start,
                    &sess_arc,
                    &rt,
                    &pop,
                );
            }
        });
    sess.winevent_tx = Some(tx.clone());
    tx
}

fn handle_tray_hover_winevent_signal(
    signal_gen: u64,
    saw_menu_popup_start: bool,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let active_ctx = {
        let sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation != signal_gen || sess.suppressed_by_click {
            return;
        }
        match sess.active.as_ref() {
            Some(ctx) if ctx.baseline_ready => ctx.clone(),
            _ => return,
        }
    };

    let cursor_px = get_cursor_pos_px().unwrap_or(active_ctx.anchor_pt_phys);
    let current_windows = snapshot_tray_top_level_windows(
        active_ctx.owner_pid,
        active_ctx.owner_hwnd,
        &active_ctx.tree_pids,
    );
    let geo = HoverGeoContext {
        icon_rect_px: active_ctx.icon_rect_px,
        cursor_px,
        menubar_rect_px: active_ctx.menubar_rect_px,
        dpi_scale: active_ctx.dpi_scale,
    };

    let (triggered, is_known_flyout, should_arm_guard) = {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation != signal_gen || sess.suppressed_by_click {
            return;
        }
        let detected = sess.detector.evaluate(&current_windows, geo);
        let hit = detected.is_some() || saw_menu_popup_start;
        if !hit {
            return;
        }
        sess.suppressed_for_current_hover = true;
        let known = sess.detector.is_known_custom_flyout(&active_ctx.stable_key);
        let arm = detected.is_some() && !sess.hover_guard_armed;
        if arm {
            sess.hover_guard_armed = true;
        }
        (hit, known, arm)
    };

    if !triggered {
        return;
    }

    let rt_ui = Arc::clone(runtime);
    let pop_ui = Arc::clone(popovers);
    runtime.menubar_handle.update(move |_, _| {
        hard_hide_tray_tooltip_bubble(&rt_ui, &pop_ui);
    });
    let known_id = is_known_flyout.then(|| active_ctx.entry.id.clone());
    runtime.broadcast_to_all_menubars(move |state| {
        let _ = state.suppress_current_tray_tooltip_hover();
        if let Some(ref id) = known_id {
            state.mark_known_custom_flyout_id(id.clone(), true);
        }
    });

    if should_arm_guard {
        let popups = stabilize_tray_app_popups_excluding(
            &active_ctx.entry,
            Some(active_ctx.menubar_rect_px),
            false,
            false,
            &active_ctx.baseline_hwnds,
        );
        if !popups.is_empty() {
            arm_tray_hover_popup_guard(
                &active_ctx.entry,
                active_ctx.baseline_hwnds.clone(),
                popups,
                Some(active_ctx.menubar_rect_px),
                Some(active_ctx.icon_rect_px),
            );
            // Refresh detected popup rects after clamping below the top MenuBar so
            // `is_cursor_inside_active_popup_with_margin` tracks settled on-screen coordinates.
            let refreshed = snapshot_tray_top_level_windows(
                active_ctx.owner_pid,
                active_ctx.owner_hwnd,
                &active_ctx.tree_pids,
            );
            let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
            if sess.generation == signal_gen && !sess.suppressed_by_click {
                let _ = sess.detector.evaluate(&refreshed, geo);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_live_menubar_callbacks(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync>,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
) -> MenuBarCallbacks {
    let local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let rt_mb_trig = Arc::clone(&runtime);
    let pop_mb_trig = Arc::clone(&popovers);
    let sp_mb_trig = Arc::clone(&spotlight);
    let ctx_trig = Arc::clone(&monitor_ctx_provider);
    let on_popover_trigger = Arc::new(move |trigger| {
        let ctx = ctx_trig();
        rt_mb_trig.set_active_focus_monitor(ctx.monitor_id);
        // Any MenuBar interaction closes the menu the previous tray owner may still be showing.
        cancel_previous_tray_menu_owner();
        handle_menubar_trigger_on_monitor(trigger, Some(ctx), &rt_mb_trig, &pop_mb_trig, &sp_mb_trig);
    });

    let rt_mb_hover = Arc::clone(&runtime);
    let pop_mb_hover = Arc::clone(&popovers);
    let ctx_hover = Arc::clone(&monitor_ctx_provider);
    let on_popover_hover = Arc::new(move |trigger| {
        let ctx = ctx_hover();
        handle_menubar_hover_switch_on_monitor(trigger, Some(ctx), &rt_mb_hover, &pop_mb_hover);
    });

    let rt_hard_hide = Arc::clone(&runtime);
    let pop_hard_hide = Arc::clone(&popovers);
    let on_tray_tooltip_hard_hide = Arc::new(move || {
        hard_hide_tray_tooltip_bubble(&rt_hard_hide, &pop_hard_hide);
    });

    let rt_tray_move = Arc::clone(&runtime);
    let local_rects_move = Arc::clone(&local_tray_rects);
    let hover_session_move = Arc::clone(&hover_session);
    let ctx_tray_move = Arc::clone(&monitor_ctx_provider);
    let pop_tray_move = Arc::clone(&popovers);
    let on_tray_pointer_move = Arc::new(move |move_ev: Option<(&str, f32)>| {
        let ctx = ctx_tray_move();
        let layout = ctx.dock_layout;
        let scale = layout.scale.max(0.5) as f32;
        let menubar_rect_px = ScreenRectPx::new(
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
            layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
        );
        match move_ev {
            Some((tray_id, anchor_x_dip)) => {
                let pt_opt = get_cursor_pos_px();
                if anchor_x_dip > 0.0
                    && let Some(pt) = pt_opt
                    && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
                {
                    return;
                }
                let entry_opt = {
                    let guard = rt_tray_move
                        .tray_entries
                        .read()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.iter().find(|t| t.id == tray_id).cloned()
                };
                let Some(entry) = entry_opt else {
                    return;
                };
                let pt = pt_opt.unwrap_or((
                    layout.menubar_pos_px.0 + (anchor_x_dip * scale).round() as i32,
                    layout.menubar_pos_px.1 + (layout.menubar_size_px.1 as i32 / 2),
                ));
                let icon_rect_px = resolve_tray_icon_rect_px(
                    tray_id,
                    anchor_x_dip,
                    is_primary,
                    layout,
                    scale,
                    menubar_rect_px,
                    &local_rects_move,
                    &rt_tray_move,
                );
                let anchor_pt_phys =
                    compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px));

                #[allow(clippy::large_enum_variant)]
                enum MoveAction {
                    InIconMove { suppressed_by_click: bool },
                    EnterNew {
                        prev_opt: Option<Box<(ActiveTrayHoverContext, bool, bool, bool)>>,
                        cur_gen: u64,
                        stable_key: TrayStableKey,
                        already_known_flyout: bool,
                        win_tx: std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>,
                    },
                }

                let action = {
                    let mut sess_guard = hover_session_move
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let sess = &mut *sess_guard;
                    if let Some(ref mut active) = sess.active
                        && active.entry.id == entry.id
                    {
                        if sess.leaving {
                            sess.leaving = false;
                            sess.generation = sess.generation.wrapping_add(1);
                        }
                        active.menubar_rect_px = menubar_rect_px;
                        active.icon_rect_px = icon_rect_px;
                        active.dpi_scale = scale;
                        active.anchor_x_dip = anchor_x_dip;
                        active.anchor_pt_phys = anchor_pt_phys;
                        MoveAction::InIconMove {
                            suppressed_by_click: sess.suppressed_by_click,
                        }
                    } else {
                        let prev_hover_open_sent = sess.hover_open_sent;
                        let prev_had_popup = sess.detector.has_active_custom_popup();
                        let prev_menubar_bottom = sess
                            .active
                            .as_ref()
                            .map_or(menubar_rect_px.bottom, |a| a.menubar_rect_px.bottom);
                        let prev_cursor_in_popup = pt.1 >= prev_menubar_bottom
                            && sess.detector.is_cursor_inside_active_popup(pt);
                        let prev_opt = sess.active.take().map(|p| {
                            Box::new((
                                p,
                                prev_hover_open_sent,
                                prev_had_popup,
                                prev_cursor_in_popup,
                            ))
                        });
                        sess.detector.end_hover();
                        set_tray_hover_winevent_watch(0, 0, None);
                        sess.generation = sess.generation.wrapping_add(1);
                        let cur_gen = sess.generation;
                        sess.suppressed_for_current_hover = false;
                        sess.suppressed_by_click = false;
                        sess.hover_open_sent = false;
                        sess.hover_guard_armed = false;
                        sess.leaving = false;

                        let stable_key = entry.stable_key();
                        let already_known_flyout =
                            sess.detector.is_known_custom_flyout(&stable_key);
                        sess.active = Some(ActiveTrayHoverContext {
                            entry: entry.clone(),
                            stable_key: stable_key.clone(),
                            owner_pid: 0,
                            owner_hwnd: entry.hwnd,
                            tree_pids: HashSet::new(),
                            supports_nin_popup: entry.version >= 4 || entry.version == 0,
                            baseline_hwnds: HashSet::new(),
                            baseline_ready: false,
                            menubar_rect_px,
                            icon_rect_px,
                            dpi_scale: scale,
                            anchor_x_dip,
                            anchor_pt_phys,
                        });
                        let win_tx = ensure_tray_hover_winevent_worker(
                            sess,
                            &hover_session_move,
                            &rt_tray_move,
                            &pop_tray_move,
                        );
                        MoveAction::EnterNew {
                            prev_opt,
                            cur_gen,
                            stable_key,
                            already_known_flyout,
                            win_tx,
                        }
                    }
                };

                match action {
                    MoveAction::InIconMove { suppressed_by_click } => {
                        if !suppressed_by_click && entry.hwnd != 0 {
                            let _ = forward_tray_hover_move(&entry, pt);
                        }
                    }
                    MoveAction::EnterNew {
                        prev_opt,
                        cur_gen,
                        stable_key,
                        already_known_flyout,
                        win_tx,
                    } => {
                        if already_known_flyout {
                            let id_known = entry.id.clone();
                            rt_tray_move.broadcast_to_all_menubars(move |state| {
                                state.mark_known_custom_flyout_id(id_known.clone(), true);
                            });
                        }
                        let open_delay_ms = u64::from(
                            rt_tray_move
                                .current_motion_config()
                                .tunables
                                .tray_hover_open_ms
                                .max(40),
                        );
                        let entry_watch = entry.clone();
                        let sess_watch = Arc::clone(&hover_session_move);
                        let rt_watch = Arc::clone(&rt_tray_move);
                        let pop_watch = Arc::clone(&pop_tray_move);
                        thread::spawn(move || {
                            if let Some(prev_box) = prev_opt {
                                let (prev, prev_open_sent, prev_had_popup, prev_in_popup) =
                                    *prev_box;
                                if prev.entry.id != entry_watch.id {
                                    if prev_open_sent && prev.supports_nin_popup && !prev_in_popup {
                                        let _ = forward_tray_hover_leave(&prev.entry, pt);
                                    }
                                    if prev_had_popup && !prev_in_popup {
                                        dismiss_lingering_hover_popups_excluding(
                                            &prev.entry,
                                            &prev.baseline_hwnds,
                                        );
                                    }
                                }
                            }

                            let owner_ctx = resolve_tray_hover_owner_context(&entry_watch);
                            let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
                            let owner_hwnd =
                                owner_ctx.as_ref().map_or(entry_watch.hwnd, |c| c.owner_hwnd);
                            let tree_pids = owner_ctx
                                .as_ref()
                                .map(|c| c.tree_pids.clone())
                                .unwrap_or_default();
                            let supports_nin_popup = owner_ctx.as_ref().is_some_and(|c| {
                                c.effective_version >= 4
                                    || (c.effective_version == 0 && !c.version_verified)
                            });

                            let initial_windows =
                                snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
                            let baseline_hwnds: HashSet<isize> = initial_windows
                                .iter()
                                .filter(|w| w.hwnd != 0 && w.is_visible && w.cloaked == 0)
                                .map(|w| w.hwnd)
                                .collect();
                            let init_geo = HoverGeoContext {
                                icon_rect_px,
                                cursor_px: pt,
                                menubar_rect_px,
                                dpi_scale: scale,
                            };

                            let reentered_popup = {
                                let mut sess =
                                    sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != cur_gen || sess.suppressed_by_click {
                                    return;
                                }
                                sess.detector.begin_hover(
                                    stable_key,
                                    owner_pid,
                                    owner_hwnd,
                                    tree_pids,
                                    &initial_windows,
                                );
                                if let Some(ref mut active) = sess.active {
                                    active.owner_pid = owner_pid;
                                    active.owner_hwnd = owner_hwnd;
                                    active.tree_pids = owner_ctx
                                        .as_ref()
                                        .map(|c| c.tree_pids.clone())
                                        .unwrap_or_default();
                                    active.supports_nin_popup = supports_nin_popup;
                                    active.baseline_hwnds = baseline_hwnds;
                                    active.baseline_ready = true;
                                }
                                let hit = sess.detector.evaluate(&initial_windows, init_geo);
                                if hit.is_some() {
                                    sess.suppressed_for_current_hover = true;
                                }
                                // Register WinEvent watch strictly inside `sess_watch` lock under
                                // the verified `cur_gen` so a stale entry thread can never
                                // overwrite or clear a newer icon's watch.
                                if owner_pid != 0 || owner_hwnd != 0 {
                                    let tx_cb = win_tx;
                                    set_tray_hover_winevent_watch(
                                        owner_pid,
                                        owner_hwnd,
                                        Some(Arc::new(move |event, _pid, _hwnd| {
                                            let _ = tx_cb.try_send(TrayHoverWinEventSignal {
                                                generation: cur_gen,
                                                event,
                                            });
                                        })),
                                    );
                                }
                                hit.is_some()
                            };

                            if reentered_popup {
                                let rt_ui = Arc::clone(&rt_watch);
                                let pop_ui = Arc::clone(&pop_watch);
                                rt_watch.menubar_handle.update(move |_, _| {
                                    hard_hide_tray_tooltip_bubble(&rt_ui, &pop_ui);
                                });
                                rt_watch.broadcast_to_all_menubars(move |state| {
                                    let _ = state.suppress_current_tray_tooltip_hover();
                                });
                            }

                            let still_active_for_move = {
                                let sess = sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                sess.generation == cur_gen && !sess.suppressed_by_click
                            };
                            if !still_active_for_move {
                                return;
                            }

                            // `t = 0 ms`: immediately send unthrottled `WM_MOUSEMOVE`.
                            let _ = forward_tray_hover_move_immediate(&entry_watch, pt);

                            if !supports_nin_popup {
                                return;
                            }

                            // Precisely wait `motion_config.tray_hover_open_ms` (default 200 ms)
                            // before delivering `NIN_POPUPOPEN (0x0406)` for `uVersion >= 4`.
                            thread::sleep(Duration::from_millis(open_delay_ms));
                            let open_anchor_opt = {
                                let sess = sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != cur_gen
                                    || sess.suppressed_by_click
                                    || sess.hover_open_sent
                                    || sess.detector.has_active_custom_popup()
                                {
                                    None
                                } else {
                                    sess.active.as_ref().map(|a| {
                                        (
                                            a.anchor_pt_phys,
                                            a.anchor_x_dip,
                                            (a.menubar_rect_px.left, a.menubar_rect_px.top),
                                            a.dpi_scale,
                                        )
                                    })
                                }
                            };
                            let Some((
                                live_anchor_pt_phys,
                                live_anchor_x_dip,
                                live_menubar_pos,
                                live_scale,
                            )) = open_anchor_opt
                            else {
                                return;
                            };

                            let cur_pt = get_cursor_pos_px().unwrap_or(live_anchor_pt_phys);
                            if live_anchor_x_dip > 0.0
                                && !cursor_within_tray_icon(
                                    cur_pt,
                                    live_menubar_pos,
                                    live_scale,
                                    live_anchor_x_dip,
                                )
                            {
                                return;
                            }

                            let mark_sent = {
                                let mut sess =
                                    sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation == cur_gen
                                    && !sess.suppressed_by_click
                                    && !sess.hover_open_sent
                                    && !sess.detector.has_active_custom_popup()
                                {
                                    sess.hover_open_sent = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            if mark_sent {
                                let _ = forward_tray_hover_open(
                                    &entry_watch,
                                    cur_pt,
                                    live_anchor_pt_phys,
                                );
                            }
                        });
                    }
                }
            }
            None => {
                let seam_grace_ms = u64::from(
                    rt_tray_move
                        .current_motion_config()
                        .tunables
                        .tray_hover_seam_grace_ms
                        .clamp(40, 150),
                );
                let leave_opt = {
                    let mut sess = hover_session_move
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if sess.suppressed_by_click {
                        // Never emit `NIN_POPUPCLOSE` or dismiss clicked menus; clear hover state
                        // cleanly so returning to this icon later starts a fresh session.
                        sess.active = None;
                        sess.leaving = false;
                        sess.suppressed_by_click = false;
                        sess.suppressed_for_current_hover = false;
                        sess.hover_open_sent = false;
                        sess.hover_guard_armed = false;
                        sess.generation = sess.generation.wrapping_add(1);
                        sess.detector.end_hover();
                        set_tray_hover_winevent_watch(0, 0, None);
                        None
                    } else if sess.leaving {
                        None
                    } else if let Some(active_ctx) = sess.active.clone() {
                        sess.leaving = true;
                        sess.generation = sess.generation.wrapping_add(1);
                        Some((active_ctx, sess.generation, sess.hover_open_sent))
                    } else {
                        None
                    }
                };
                if let Some((prev_ctx, leave_gen, initial_hover_open_sent)) = leave_opt {
                    let sess_leave = Arc::clone(&hover_session_move);
                    let rt_leave = Arc::clone(&rt_tray_move);
                    thread::spawn(move || {
                        let margin_px = (6.0 * prev_ctx.dpi_scale).round() as i32;
                        let mut known_synced = false;
                        let half_a = seam_grace_ms / 2;
                        let half_b = seam_grace_ms.saturating_sub(half_a);
                        for step_ms in [half_a, half_b] {
                            thread::sleep(Duration::from_millis(step_ms));
                            let still_leaving = {
                                let sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                sess.generation == leave_gen && !sess.suppressed_by_click
                            };
                            if !still_leaving {
                                return;
                            }
                            let _ = stabilize_tray_app_popups_excluding(
                                &prev_ctx.entry,
                                Some(prev_ctx.menubar_rect_px),
                                false,
                                false,
                                &prev_ctx.baseline_hwnds,
                            );
                            let live_wins = snapshot_tray_top_level_windows(
                                prev_ctx.owner_pid,
                                prev_ctx.owner_hwnd,
                                &prev_ctx.tree_pids,
                            );
                            let cur_pt = get_cursor_pos_px().unwrap_or((0, 0));
                            let geo = HoverGeoContext {
                                icon_rect_px: prev_ctx.icon_rect_px,
                                cursor_px: cur_pt,
                                menubar_rect_px: prev_ctx.menubar_rect_px,
                                dpi_scale: prev_ctx.dpi_scale,
                            };
                            let newly_known = {
                                let mut sess =
                                    sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != leave_gen || sess.suppressed_by_click {
                                    return;
                                }
                                let _ = sess.detector.evaluate(&live_wins, geo);
                                !known_synced
                                    && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key)
                            };
                            if newly_known {
                                known_synced = true;
                                let known_id = prev_ctx.entry.id.clone();
                                rt_leave.broadcast_to_all_menubars(move |state| {
                                    state.mark_known_custom_flyout_id(known_id.clone(), true);
                                });
                            }
                        }

                        for _ in 0..750 {
                            let cur_pt = get_cursor_pos_px().unwrap_or((0, 0));
                            let in_icon = prev_ctx.anchor_x_dip > 0.0
                                && cursor_within_tray_icon(
                                    cur_pt,
                                    (prev_ctx.menubar_rect_px.left, prev_ctx.menubar_rect_px.top),
                                    prev_ctx.dpi_scale,
                                    prev_ctx.anchor_x_dip,
                                );
                            let live_wins = snapshot_tray_top_level_windows(
                                prev_ctx.owner_pid,
                                prev_ctx.owner_hwnd,
                                &prev_ctx.tree_pids,
                            );
                            let geo = HoverGeoContext {
                                icon_rect_px: prev_ctx.icon_rect_px,
                                cursor_px: cur_pt,
                                menubar_rect_px: prev_ctx.menubar_rect_px,
                                dpi_scale: prev_ctx.dpi_scale,
                            };
                            let (newly_known, finalize) = {
                                let mut sess =
                                    sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != leave_gen || sess.suppressed_by_click {
                                    return;
                                }
                                let _ = sess.detector.evaluate(&live_wins, geo);
                                let newly_known = !known_synced
                                    && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key);
                                let inside_popup = is_cursor_inside_tray_popup_below_menubar(
                                    &sess.detector,
                                    cur_pt,
                                    prev_ctx.menubar_rect_px,
                                    margin_px,
                                );
                                let done = if !in_icon && !inside_popup {
                                    let should_send_close = (sess.hover_open_sent
                                        || initial_hover_open_sent)
                                        && prev_ctx.supports_nin_popup;
                                    let had_popup = sess.detector.has_active_custom_popup();
                                    sess.active = None;
                                    sess.leaving = false;
                                    sess.suppressed_for_current_hover = false;
                                    sess.suppressed_by_click = false;
                                    sess.hover_open_sent = false;
                                    sess.hover_guard_armed = false;
                                    sess.detector.end_hover();
                                    set_tray_hover_winevent_watch(0, 0, None);
                                    Some((should_send_close, had_popup))
                                } else {
                                    if inside_popup {
                                        sess.suppressed_for_current_hover = true;
                                    }
                                    None
                                };
                                (newly_known, done)
                            };
                            if newly_known {
                                known_synced = true;
                                let known_id = prev_ctx.entry.id.clone();
                                rt_leave.broadcast_to_all_menubars(move |state| {
                                    state.mark_known_custom_flyout_id(known_id.clone(), true);
                                });
                            }

                            if let Some((should_send_close, had_popup)) = finalize {
                                if should_send_close {
                                    let _ = forward_tray_hover_leave(&prev_ctx.entry, cur_pt);
                                }
                                if had_popup {
                                    thread::sleep(Duration::from_millis(120));
                                    let allow_dismiss = {
                                        let sess =
                                            sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                        sess.generation == leave_gen && !sess.suppressed_by_click
                                    };
                                    if allow_dismiss {
                                        dismiss_lingering_hover_popups_excluding(
                                            &prev_ctx.entry,
                                            &prev_ctx.baseline_hwnds,
                                        );
                                    }
                                }
                                return;
                            }

                            thread::sleep(Duration::from_millis(80));
                        }

                        let final_close = {
                            let mut sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                            if sess.generation == leave_gen && !sess.suppressed_by_click {
                                let should_send_close = (sess.hover_open_sent
                                    || initial_hover_open_sent)
                                    && prev_ctx.supports_nin_popup;
                                let had_popup = sess.detector.has_active_custom_popup();
                                sess.active = None;
                                sess.leaving = false;
                                sess.suppressed_for_current_hover = false;
                                sess.suppressed_by_click = false;
                                sess.hover_open_sent = false;
                                sess.hover_guard_armed = false;
                                sess.detector.end_hover();
                                set_tray_hover_winevent_watch(0, 0, None);
                                Some((should_send_close, had_popup))
                            } else {
                                None
                            }
                        };
                        if let Some((should_send_close, had_popup)) = final_close {
                            let pt = get_cursor_pos_px().unwrap_or((0, 0));
                            if should_send_close {
                                let _ = forward_tray_hover_leave(&prev_ctx.entry, pt);
                            }
                            if had_popup {
                                dismiss_lingering_hover_popups_excluding(
                                    &prev_ctx.entry,
                                    &prev_ctx.baseline_hwnds,
                                );
                            }
                        }
                    });
                }
            }
        }
    });

    let rt_tray_hover = Arc::clone(&runtime);
    let local_rects_hover = Arc::clone(&local_tray_rects);
    let pop_tray_hover = Arc::clone(&popovers);
    let hover_session_dwell = Arc::clone(&hover_session);
    let ctx_tray_hover = Arc::clone(&monitor_ctx_provider);
    let on_tray_hover = Arc::new(move |hover_ev: Option<(&str, &str, f32)>| match hover_ev {
        Some((tray_id, tooltip, anchor_x_dip)) => {
            let ctx = ctx_tray_hover();
            let layout = ctx.dock_layout;
            let scale = layout.scale.max(0.5) as f32;
            let pt_opt = get_cursor_pos_px();
            if let Some(pt) = pt_opt
                && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
            {
                hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                return;
            }
            let menubar_rect_px = ScreenRectPx::new(
                layout.menubar_pos_px.0,
                layout.menubar_pos_px.1,
                layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
                layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
            );
            let icon_rect_px = resolve_tray_icon_rect_px(
                tray_id,
                anchor_x_dip,
                is_primary,
                layout,
                scale,
                menubar_rect_px,
                &local_rects_hover,
                &rt_tray_hover,
            );
            let cursor_px = pt_opt.unwrap_or_else(|| {
                compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px))
            });

            // `TrayTooltipFsm` in `shell-ui` already drove `550 ms / 480 ms / 750 ms`.
            // Perform a live pre-show custom-popup check without stacking any secondary sleep!
            enum PreCheck {
                Suppressed { known_id: Option<String> },
                EvaluateLive { cur_gen: u64, active: Box<ActiveTrayHoverContext> },
                EvaluateFallback,
            }

            let pre_check = {
                let mut sess_guard = hover_session_dwell
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let sess = &mut *sess_guard;
                if let Some(ref active) = sess.active
                    && active.entry.id == tray_id
                {
                    if sess.suppressed_by_click || sess.suppressed_for_current_hover {
                        let known = sess
                            .detector
                            .is_known_custom_flyout(&active.stable_key)
                            .then(|| active.entry.id.clone());
                        PreCheck::Suppressed { known_id: known }
                    } else if sess.detector.has_active_custom_popup() {
                        sess.suppressed_for_current_hover = true;
                        let known = sess
                            .detector
                            .is_known_custom_flyout(&active.stable_key)
                            .then(|| active.entry.id.clone());
                        PreCheck::Suppressed { known_id: known }
                    } else if active.baseline_ready
                        && (active.owner_pid != 0 || active.owner_hwnd != 0)
                    {
                        PreCheck::EvaluateLive {
                            cur_gen: sess.generation,
                            active: Box::new(active.clone()),
                        }
                    } else {
                        PreCheck::EvaluateFallback
                    }
                } else {
                    PreCheck::EvaluateFallback
                }
            };

            match pre_check {
                PreCheck::Suppressed { known_id } => {
                    hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                    rt_tray_hover.broadcast_to_all_menubars(move |state| {
                        let _ = state.suppress_current_tray_tooltip_hover();
                        if let Some(ref id) = known_id {
                            state.mark_known_custom_flyout_id(id.clone(), true);
                        }
                    });
                    return;
                }
                PreCheck::EvaluateLive { cur_gen, active } => {
                    let current_windows = snapshot_tray_top_level_windows(
                        active.owner_pid,
                        active.owner_hwnd,
                        &active.tree_pids,
                    );
                    let geo = HoverGeoContext {
                        icon_rect_px,
                        cursor_px,
                        menubar_rect_px,
                        dpi_scale: scale,
                    };
                    let (blocked, known_id, should_arm_guard) = {
                        let mut sess = hover_session_dwell
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if sess.generation != cur_gen
                            || sess.suppressed_by_click
                            || sess.suppressed_for_current_hover
                        {
                            (true, None, false)
                        } else {
                            let _ = sess.detector.evaluate(&current_windows, geo);
                            if sess.detector.has_active_custom_popup() {
                                sess.suppressed_for_current_hover = true;
                                let known = sess
                                    .detector
                                    .is_known_custom_flyout(&active.stable_key)
                                    .then(|| active.entry.id.clone());
                                let arm = !sess.hover_guard_armed;
                                if arm {
                                    sess.hover_guard_armed = true;
                                }
                                (true, known, arm)
                            } else {
                                (false, None, false)
                            }
                        }
                    };
                    if blocked {
                        hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                        rt_tray_hover.broadcast_to_all_menubars(move |state| {
                            let _ = state.suppress_current_tray_tooltip_hover();
                            if let Some(ref id) = known_id {
                                state.mark_known_custom_flyout_id(id.clone(), true);
                            }
                        });
                        if should_arm_guard {
                            let sess_arm = Arc::clone(&hover_session_dwell);
                            thread::spawn(move || {
                                let popups = stabilize_tray_app_popups_excluding(
                                    &active.entry,
                                    Some(menubar_rect_px),
                                    false,
                                    false,
                                    &active.baseline_hwnds,
                                );
                                if !popups.is_empty() {
                                    arm_tray_hover_popup_guard(
                                        &active.entry,
                                        active.baseline_hwnds.clone(),
                                        popups,
                                        Some(menubar_rect_px),
                                        Some(icon_rect_px),
                                    );
                                    let refreshed = snapshot_tray_top_level_windows(
                                        active.owner_pid,
                                        active.owner_hwnd,
                                        &active.tree_pids,
                                    );
                                    let mut sess =
                                        sess_arm.lock().unwrap_or_else(|e| e.into_inner());
                                    if sess.generation == cur_gen && !sess.suppressed_by_click {
                                        let _ = sess.detector.evaluate(&refreshed, geo);
                                    }
                                }
                            });
                        }
                        return;
                    }
                }
                PreCheck::EvaluateFallback => {
                    // Fallback when `on_tray_pointer_move` did not run for `tray_id` (or its
                    // baseline is not yet ready): inspect live top-level windows with a temporary
                    // `ExternalTrayPopupDetector` to catch Condition C custom flyouts / `#32768`
                    // menus below the MenuBar without inheriting another icon's suppression lock.
                    let entry_opt = {
                        let guard = rt_tray_hover
                            .tray_entries
                            .read()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.iter().find(|t| t.id == tray_id).cloned()
                    };
                    if let Some(entry) = entry_opt {
                        let owner_ctx = resolve_tray_hover_owner_context(&entry);
                        let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
                        let owner_hwnd = owner_ctx.as_ref().map_or(entry.hwnd, |c| c.owner_hwnd);
                        let tree_pids = owner_ctx
                            .as_ref()
                            .map(|c| c.tree_pids.clone())
                            .unwrap_or_default();
                        let current_windows =
                            snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
                        let geo = HoverGeoContext {
                            icon_rect_px,
                            cursor_px,
                            menubar_rect_px,
                            dpi_scale: scale,
                        };
                        let mut fallback_detector = ExternalTrayPopupDetector::new();
                        fallback_detector.begin_hover(
                            entry.stable_key(),
                            owner_pid,
                            owner_hwnd,
                            tree_pids,
                            &current_windows,
                        );
                        if fallback_detector.evaluate(&current_windows, geo).is_some() {
                            hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                            rt_tray_hover.broadcast_to_all_menubars(move |state| {
                                let _ = state.suppress_current_tray_tooltip_hover();
                            });
                            return;
                        }
                    }
                }
            }

            show_tray_tooltip_bubble_on_monitor(
                tray_id,
                tooltip,
                anchor_x_dip,
                Some(ctx),
                &rt_tray_hover,
                &pop_tray_hover,
            );
        }
        None => {
            hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
        }
    });

    let rt_tray_rect = Arc::clone(&runtime);
    let local_rects_write = Arc::clone(&local_tray_rects);
    let ctx_tray_rect = Arc::clone(&monitor_ctx_provider);
    let on_tray_rect = Arc::new(move |id: Option<&str>, rect_dip: [f32; 4]| {
        let rect_px = if rect_dip[2] <= 0.0 || rect_dip[3] <= 0.0 {
            ScreenRectPx::new(0, 0, 0, 0)
        } else {
            let layout = ctx_tray_rect().dock_layout;
            let scale = layout.scale.max(0.5) as f32;
            let ox = layout.menubar_pos_px.0 as f32;
            let left = (ox + rect_dip[0] * scale).round() as i32;
            let right = (ox + (rect_dip[0] + rect_dip[2]) * scale).round() as i32;
            let top = layout.menubar_pos_px.1;
            let bottom = layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32;
            ScreenRectPx::new(left, top, right, bottom)
        };
        if let Some(tray_id) = id {
            let mut local = local_rects_write
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if rect_px.is_empty() {
                local.remove(tray_id);
            } else {
                local.insert(tray_id.to_string(), rect_px);
            }
        }
        if is_primary {
            rt_tray_rect.update_tray_screen_rect(id, rect_px);
        }
    });

    let rt_tray = Arc::clone(&runtime);
    let local_rects_click = Arc::clone(&local_tray_rects);
    let pop_tray_click = Arc::clone(&popovers);
    let hover_session_click = Arc::clone(&hover_session);
    let ctx_tray_click = Arc::clone(&monitor_ctx_provider);
    let on_tray_click = Arc::new(move |tray_id: &str, ev: TrayClickEvent| {
        let ctx = ctx_tray_click();
        rt_tray.set_active_focus_monitor(ctx.monitor_id);
        hard_hide_tray_tooltip_bubble(&rt_tray, &pop_tray_click);
        if let Ok(mut ctrl) = pop_tray_click.lock() {
            ctrl.close(&rt_tray);
        }
        rt_tray.broadcast_to_all_menubars_if(|state| {
            let _ = state.on_tray_mouse_button_down();
            false
        });
        let prev_hover = {
            let mut sess = hover_session_click
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sess.detector.mark_clicked();
            sess.generation = sess.generation.wrapping_add(1);
            sess.suppressed_for_current_hover = true;
            sess.suppressed_by_click = true;
            sess.leaving = false;
            let had_flyout = sess.detector.has_active_custom_popup();
            let prev_open_sent = sess.hover_open_sent;
            sess.hover_open_sent = false;
            sess.hover_guard_armed = false;
            let prev = if sess.active.as_ref().is_some_and(|a| a.entry.id == tray_id) {
                sess.active.clone()
            } else {
                sess.active.take()
            };
            set_tray_hover_winevent_watch(0, 0, None);
            prev.map(|p| (p, prev_open_sent, had_flyout))
        };

        let entry_opt = {
            let guard = rt_tray
                .tray_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            guard.iter().find(|t| t.id == tray_id).cloned()
        };
        if let Some(entry) = entry_opt {
            // Clear unread blinking lock-free before spawning Win32 click forwarding so collapsed
            // auto-peeking icons retract immediately across all monitors without holding locks
            // across `SendMessageTimeoutW` / `PostMessageW`.
            let _ = rt_tray.notify_tray_slot_clicked(entry.runtime_key(), &entry.id);
            let layout = ctx.dock_layout;
            let menubar_rect_px = ScreenRectPx::new(
                layout.menubar_pos_px.0,
                layout.menubar_pos_px.1,
                layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
                layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
            );
            let stored_rect = local_rects_click
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(tray_id)
                .copied()
                .or_else(|| {
                    if is_primary {
                        rt_tray
                            .tray_screen_rects
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .items
                            .get(tray_id)
                            .copied()
                    } else {
                        None
                    }
                });
            if let Some(r) = stored_rect {
                // Keep Shell_NotifyIconGetRect mirrored to the exact clicked monitor's MenuBar rect.
                rt_tray.update_tray_screen_rect(Some(tray_id), r);
            }
            let click_pt_phys = get_cursor_pos_px().unwrap_or_else(|| {
                if let Some(r) = stored_rect {
                    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                } else {
                    (
                        layout.menubar_pos_px.0 + (layout.menubar_size_px.0 as i32 / 2),
                        layout.menubar_pos_px.1 + (layout.menubar_size_px.1 as i32 / 2),
                    )
                }
            });
            // Tray callback protocol (WM_CONTEXTMENU / NOTIFYICON_VERSION_4 wParam) requires
            // PHYSICAL screen pixels: icon center x, icon bottom inset 2 px — never DIP.
            let anchor_pt_phys = stored_rect
                .map(|r| compute_tray_click_anchor_pt_phys(r, Some(menubar_rect_px)))
                .unwrap_or((click_pt_phys.0, menubar_rect_px.bottom));
            let kind = match ev {
                TrayClickEvent::LeftClick => TrayClickKind::LeftClick,
                TrayClickEvent::DoubleClick => TrayClickKind::DoubleClick,
                TrayClickEvent::RightClick => TrayClickKind::RightClick,
            };
            thread::spawn(move || {
                struct TrayClickTlsCleanup;
                impl Drop for TrayClickTlsCleanup {
                    fn drop(&mut self) {
                        release_thread_tray_uia();
                    }
                }
                let _tls_cleanup = TrayClickTlsCleanup;
                if let Some((prev, prev_open_sent, had_flyout)) = prev_hover {
                    if prev_open_sent && prev.supports_nin_popup {
                        let _ = forward_tray_hover_leave(&prev.entry, click_pt_phys);
                    }
                    if prev.entry.id != entry.id
                        || (kind == TrayClickKind::RightClick && had_flyout)
                    {
                        dismiss_lingering_hover_popups_excluding(
                            &prev.entry,
                            &prev.baseline_hwnds,
                        );
                    }
                }
                // Never present any shell-drawn substitute menu: the native app owns 100% of its
                // tray menu / flyout lifetime. Outcomes are logged for diagnostics only.
                if let Err(err) = forward_tray_click_at_anchor(
                    &entry,
                    kind,
                    anchor_pt_phys.0,
                    anchor_pt_phys.1,
                    Some(menubar_rect_px),
                    stored_rect,
                ) {
                    eprintln!("[shell-app] forward_tray_click_at_anchor failed: {err}")
                }
            });
        }
    });

    let rt_tray_reorder = Arc::clone(&runtime);
    let ctx_tray_reorder = Arc::clone(&monitor_ctx_provider);
    let on_tray_reorder = Arc::new(move |commit: &TrayReorderCommit| {
        let mon_id = ctx_tray_reorder().monitor_id;
        rt_tray_reorder.commit_tray_reorder(commit, mon_id);
    });

    let rt_tray_expand = Arc::clone(&runtime);
    let ctx_tray_expand = Arc::clone(&monitor_ctx_provider);
    let on_tray_expand_changed = Arc::new(move |expanded: bool| {
        let mon_id = ctx_tray_expand().monitor_id;
        rt_tray_expand.set_tray_expanded_from_ui(expanded, mon_id);
    });

    let rt_scroll = Arc::clone(&runtime);
    let hud_scroll = Arc::clone(&volume_hud);
    let on_volume_scroll = Arc::new(move |delta_percent: i8| {
        let (applied, desired_muted) = rt_scroll.apply_user_volume_delta(delta_percent);
        if !rt_scroll.is_control_center_open()
            && let Ok(mut hud) = hud_scroll.lock()
        {
            hud.show(applied, desired_muted, &rt_scroll, monotonic_now_ms());
        }
    });

    let rt_clock_alt = Arc::clone(&runtime);
    let on_clock_alt_click = Arc::new(move || {
        let _ = rt_clock_alt.toggle_do_not_disturb();
    });

    let rt_net_hover = Arc::clone(&runtime);
    let pop_net_hover = Arc::clone(&popovers);
    let ctx_net_hover = Arc::clone(&monitor_ctx_provider);
    let on_network_hover = Arc::new(move |hover_ev: Option<(&str, f32)>| match hover_ev {
        Some((tooltip, anchor_x_dip)) => {
            let ctx = ctx_net_hover();
            if !rt_net_hover.is_headless
                && let Some(pt) = get_cursor_pos_px()
            {
                let layout = ctx.dock_layout;
                let scale = (layout.scale as f32).max(0.5);
                let local_x = (pt.0 - layout.menubar_pos_px.0) as f32 / scale;
                let local_y = (pt.1 - layout.menubar_pos_px.1) as f32 / scale;
                if (local_x - anchor_x_dip).abs() > 16.0
                    || !(0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
                {
                    hide_menubar_network_hover_tooltip(&rt_net_hover, &pop_net_hover);
                    return;
                }
            }
            show_menubar_network_hover_tooltip_on_monitor(
                tooltip,
                anchor_x_dip,
                Some(ctx),
                &rt_net_hover,
                &pop_net_hover,
            );
        }
        None => {
            hide_menubar_network_hover_tooltip(&rt_net_hover, &pop_net_hover);
        }
    });

    MenuBarCallbacks {
        on_popover_trigger: Some(on_popover_trigger),
        on_popover_hover: Some(on_popover_hover),
        on_network_hover: Some(on_network_hover),
        on_tray_hover: Some(on_tray_hover),
        on_tray_tooltip_hard_hide: Some(on_tray_tooltip_hard_hide),
        on_tray_pointer_move: Some(on_tray_pointer_move),
        on_tray_click: Some(on_tray_click),
        on_tray_rect: Some(on_tray_rect),
        on_tray_reorder: Some(on_tray_reorder),
        on_tray_expand_changed: Some(on_tray_expand_changed),
        on_tray_drag_capture_changed: Some(drag_capture_cb),
        on_volume_scroll: Some(on_volume_scroll),
        on_clock_alt_click: Some(on_clock_alt_click),
        ..MenuBarCallbacks::default()
    }
}

static SECONDARY_MENUBAR_COMPOSITORS: OnceLock<
    Mutex<HashMap<isize, Arc<Mutex<MenuBarCompositorState>>>>,
> = OnceLock::new();

fn secondary_menubar_compositor_for_monitor(
    monitor_id: isize,
) -> Option<Arc<Mutex<MenuBarCompositorState>>> {
    if monitor_id == 0 {
        return None;
    }
    SECONDARY_MENUBAR_COMPOSITORS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&monitor_id)
        .cloned()
}

struct SecondaryMenuBarInstance {
    runtime: Arc<SecondaryMenuBarRuntime>,
    compositor: Arc<Mutex<MenuBarCompositorState>>,
}

/// STA UI-thread manager owning `N - 1` independent non-primary monitor `MenuBar` windows.
#[derive(Default)]
struct SecondaryMenuBarHost {
    generation: u64,
    instances: HashMap<isize, Arc<SecondaryMenuBarInstance>>,
}

impl SecondaryMenuBarHost {
    fn snapshot_instances(
        &self,
    ) -> Vec<(
        Arc<SecondaryMenuBarRuntime>,
        Arc<Mutex<MenuBarCompositorState>>,
    )> {
        self.instances
            .values()
            .map(|inst| (Arc::clone(&inst.runtime), Arc::clone(&inst.compositor)))
            .collect()
    }

    /// Reconciles independent non-primary `MenuBar` windows strictly on Rune's STA UI thread
    /// against `enumerate_all_monitor_metrics()`. Always refreshes `ShellRuntime`'s `MonitorTopology`.
    #[allow(clippy::too_many_arguments)]
    fn reconcile_on_ui_thread(
        &mut self,
        shell_rt: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        spotlight: &Arc<Mutex<SpotlightController>>,
        volume_hud: &Arc<Mutex<VolumeHudController>>,
        hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    ) {
        let displays: Vec<DisplayDescriptor> = enumerate_all_monitor_metrics();
        shell_rt.refresh_monitor_topology(displays.clone());

        let existing: HashMap<isize, MonitorMetrics> = self
            .instances
            .iter()
            .map(|(&hmon, inst)| (hmon, inst.runtime.current_descriptor().metrics))
            .collect();
        let plan = plan_secondary_menubar_reconciliation(&displays, &existing);

        let topology_mutated =
            !plan.remove.is_empty() || !plan.update.is_empty() || !plan.add.is_empty();

        // 1. Tear down removed monitors cleanly.
        for hmon in plan.remove {
            SECONDARY_MENUBAR_COMPOSITORS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&hmon);
            clear_menubar_trigger_rects_for_monitor(hmon);
            shell_rt.unregister_secondary_menubar_handle(hmon);
            if let Some(inst) = self.instances.remove(&hmon) {
                let sec_hwnd = inst.runtime.menubar_hwnd.load(Ordering::Acquire);
                unregister_menubar_appbar_hwnd(sec_hwnd);
                if let Ok(mut comp) = inst.compositor.lock() {
                    comp.detach_hwnd(shell_rt);
                }
                inst.runtime.window_handle.close();
            }
        }

        // 2. Reconfigure existing secondary MenuBars whose resolution or DPI changed.
        for desc in plan.update {
            if let Some(inst) = self.instances.get(&desc.hmonitor) {
                let next_layout =
                    compute_monitor_shell_layout(desc.metrics, 0, DockLayoutConfig::default());
                *inst
                    .runtime
                    .descriptor
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = desc;
                inst.runtime.update_layout(next_layout);
                if let Ok(mut comp) = inst.compositor.lock() {
                    comp.enqueue_reconfigure_layout(next_layout);
                }
                let width_dip = next_layout.menubar_size_dip.0;
                inst.runtime.app_handle.update(move |ms, _| {
                    ms.window_width_dip = width_dip;
                    ms.monitor_id = desc.hmonitor;
                });
            }
        }

        // 3. Spawn newly attached secondary MenuBars (never sharing primary MENUBAR_COMPOSITOR_SLOT).
        if plan.add.is_empty() {
            if topology_mutated {
                shell_rt.request_workarea_setup_for_topology_if_changed(None);
            }
            return;
        }
        let locale = shell_rt.locale();
        let seeded_tray = shell_rt
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let last_sys = shell_rt
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let active_focus = shell_rt.active_focus_monitor();
        let motion_cfg = shell_rt.current_motion_config();
        let reduce_motion = shell_rt.effective_reduce_motion();
        let reduce_transparency = shell_rt.effective_reduce_transparency();
        let dnd = shell_rt.is_do_not_disturb();
        let alt_held = shell_rt.is_option_alt_held();
        let light_wp = shell_rt.is_menubar_light_wallpaper();
        let primary_hmon = shell_rt.primary_monitor_id();
        let primary_mode = shell_rt.monitor_window_mode(primary_hmon);

        for desc in plan.add {
            self.generation = self.generation.saturating_add(1);
            let key = format_secondary_menubar_window_key(desc.hmonitor, self.generation);
            let sec_layout =
                compute_monitor_shell_layout(desc.metrics, 0, DockLayoutConfig::default());
            let sec_mode = shell_rt.monitor_window_mode(desc.hmonitor);
            let initial_backdrop_mode =
                resolve_menubar_backdrop_mode(primary_mode, sec_mode, reduce_transparency);
            let sec_comp = Arc::new(Mutex::new(
                MenuBarCompositorState::new_for_monitor(desc.hmonitor, false, sec_layout)
                    .with_initial_appearance(initial_backdrop_mode, reduce_transparency),
            ));
            let mut init_mb_state = build_fast_initial_menubar_state(
                MenuBarCallbacks::default(),
                locale,
                &shell_rt.icon_store,
                &seeded_tray,
            );
            apply_system_status(&mut init_mb_state, &last_sys, locale);
            init_mb_state.window_width_dip = sec_layout.menubar_size_dip.0;
            init_mb_state.monitor_id = desc.hmonitor;
            let is_active_mon = active_focus == desc.hmonitor;
            init_mb_state.set_active_monitor(is_active_mon);
            init_mb_state.motion_config = motion_cfg.clone();
            init_mb_state.reduce_motion = reduce_motion;
            init_mb_state.set_reduce_transparency(reduce_transparency);
            init_mb_state.backdrop_mode = initial_backdrop_mode;
            init_mb_state.do_not_disturb = dnd;
            init_mb_state.option_alt_held = alt_held;
            init_mb_state.light_wallpaper_top = light_wp;
            init_mb_state.tray_zones_explicit = true;
            init_mb_state.tray_expanded = shell_rt.tray_is_expanded();
            let seeded_known_flyout_ids: HashSet<String> = {
                let sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
                let known_keys = sess.detector.known_custom_flyout_icons();
                seeded_tray
                    .iter()
                    .filter(|entry| known_keys.contains(&entry.stable_key()))
                    .map(|entry| entry.id.clone())
                    .collect()
            };
            if !seeded_known_flyout_ids.is_empty() {
                init_mb_state.set_known_custom_flyout_ids(seeded_known_flyout_ids);
            }

            SECONDARY_MENUBAR_COMPOSITORS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(desc.hmonitor, Arc::clone(&sec_comp));
            let sec_app = App::new(AppSpec {
                poll: Some(menubar_poll),
                ..AppSpec::new(
                    "Rune MenuBar Secondary",
                    sec_layout.menubar_size_dip,
                    MenuBarState::default,
                    menubar_view,
                )
            })
            .frame_latency(1)
            .init(move || init_mb_state)
            .on_window_geometry(|state, geom, _| {
                let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                    geom.scale_factor as f32
                } else {
                    1.0
                };
                let width_dip = (geom.physical_size.0 as f32) / scale;
                let height_dip = (geom.physical_size.1 as f32) / scale;
                let width_changed = (state.window_width_dip - width_dip).abs() > 0.5;
                state.window_width_dip = width_dip;
                if let Some(comp) = secondary_menubar_compositor_for_monitor(state.monitor_id)
                    && let Ok(mut guard) = comp.lock()
                {
                    guard.apply_geometry(width_dip, height_dip, scale);
                }
                width_changed
            })
            .on_frame_drawn(|rt| {
                if let Some(comp) = secondary_menubar_compositor_for_monitor(rt.state.monitor_id)
                    && let Ok(mut guard) = comp.lock()
                {
                    guard.sync_presented_backdrop_mode(
                        rt.state.backdrop_mode,
                        rt.state.reduce_transparency,
                    );
                }
            });

            let sec_app_handle = sec_app.handle();
            let comp_wake = Arc::downgrade(&sec_comp);
            let handle_wake = sec_app_handle.clone();
            let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if let Some(c_arc) = comp_wake.upgrade()
                    && let Ok(c) = c_arc.lock()
                {
                    let _ = c.post_state_updated();
                }
                handle_wake.wake();
            });

            let sec_rt_slot: Arc<Mutex<Option<Arc<SecondaryMenuBarRuntime>>>> =
                Arc::new(Mutex::new(None));
            let created_hwnd = Arc::new(AtomicIsize::new(0));
            let created_hwnd_cb = Arc::clone(&created_hwnd);
            let sec_comp_created = Arc::clone(&sec_comp);
            let rt_created = Arc::clone(shell_rt);
            let pop_created = Arc::clone(popovers);
            let sp_created = Arc::clone(spotlight);
            let hud_created = Arc::clone(volume_hud);
            let hover_created = Arc::clone(hover_session);
            let slot_created = Arc::clone(&sec_rt_slot);
            let handle_created = sec_app_handle.clone();
            let hmon = desc.hmonitor;

            let win_spec = WindowSpec::from_app(key.clone(), sec_app)
                .configured_options(shell_overlay_window_options(
                    sec_layout.menubar_pos_px,
                    Some(sec_layout.menubar_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if let Some(hwnd) = extract_win32_hwnd(&handle) {
                        created_hwnd_cb.store(hwnd, Ordering::Release);
                        rt_created.register_own_hwnd(hwnd);
                        rt_created.set_secondary_menubar_hwnd(hmon, hwnd);
                        let _ = install_menubar_appbar_subclass(hwnd, hmon);
                        if let Some(sec_rt) = slot_created
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone()
                        {
                            sec_rt.menubar_hwnd.store(hwnd, Ordering::Release);
                        }
                        let rt_disp = Arc::downgrade(&rt_created);
                        let on_display_change: Arc<dyn Fn(DisplayChangeKind) + Send + Sync> =
                            Arc::new(move |kind: DisplayChangeKind| {
                                if kind == DisplayChangeKind::SettingChangeWorkArea {
                                    return;
                                }
                                let Some(rt_ui) = rt_disp.upgrade() else {
                                    return;
                                };
                                rt_ui.mark_display_dirty();
                                rt_ui.schedule_multi_monitor_reconcile();
                            });
                        // Execute Win32 style + initial `SetWindowPos` BEFORE acquiring compositor lock.
                        prepare_menubar_hwnd_unlocked(hwnd, sec_layout);
                        if let Ok(mut comp) = sec_comp_created.lock() {
                            comp.attach_hwnd(
                                &handle,
                                hwnd,
                                hmon,
                                sec_layout,
                                handle_created.clone(),
                                on_display_change,
                                &hover_created,
                                &rt_created,
                                &pop_created,
                                &sp_created,
                                &hud_created,
                            );
                        }
                        rt_created.request_workarea_setup_for_topology_if_changed(None);
                    }
                });

            let window_handle = rune::open_window(win_spec);
            let sec_rt = Arc::new(SecondaryMenuBarRuntime::new(
                desc,
                key,
                sec_layout,
                window_handle,
                sec_app_handle.clone(),
            ));
            sec_rt.set_backdrop_mode(initial_backdrop_mode);
            let initial_hwnd = created_hwnd.load(Ordering::Acquire);
            if initial_hwnd != 0 {
                sec_rt.menubar_hwnd.store(initial_hwnd, Ordering::Release);
            }
            *sec_rt_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&sec_rt));

            let comp_ctx = Arc::clone(&sec_comp);
            let rt_ctx = Arc::clone(shell_rt);
            let ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> =
                Arc::new(move || {
                    comp_ctx
                        .lock()
                        .map(|c| c.current_monitor_context(&rt_ctx))
                        .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
                });
            let comp_drag_cap = Arc::downgrade(&sec_comp);
            let sec_drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |active| {
                if let Some(c_arc) = comp_drag_cap.upgrade()
                    && let Ok(c) = c_arc.lock()
                {
                    if active {
                        c.begin_drag_capture();
                    } else {
                        c.end_drag_capture();
                    }
                }
            });
            let cbs = build_live_menubar_callbacks(
                false,
                ctx_provider,
                sec_drag_capture_cb,
                Arc::clone(hover_session),
                Arc::clone(shell_rt),
                Arc::clone(popovers),
                Arc::clone(spotlight),
                Arc::clone(volume_hud),
            );
            sec_app_handle.update(move |state, _| {
                state.callbacks = cbs;
            });

            let live_hwnd = created_hwnd.load(Ordering::Acquire);
            if live_hwnd != 0 {
                sec_rt.menubar_hwnd.store(live_hwnd, Ordering::Release);
            }
            shell_rt.register_secondary_menubar_handle(
                desc.hmonitor,
                sec_app_handle,
                wake_fn,
                live_hwnd,
            );
            // Re-sync in case `on_created` completed between `open_window` and registration.
            let final_hwnd = created_hwnd.load(Ordering::Acquire);
            if final_hwnd != 0 {
                sec_rt.menubar_hwnd.store(final_hwnd, Ordering::Release);
                shell_rt.set_secondary_menubar_hwnd(desc.hmonitor, final_hwnd);
                if sec_rt
                    .window_handle
                    .scale()
                    .is_some_and(|s| (s - sec_layout.scale).abs() > 1e-3)
                    && let Ok(mut comp) = sec_comp.lock()
                {
                    comp.enqueue_reconfigure_layout(sec_layout);
                }
            }
            self.instances.insert(
                desc.hmonitor,
                Arc::new(SecondaryMenuBarInstance {
                    runtime: sec_rt,
                    compositor: sec_comp,
                }),
            );
        }
        if topology_mutated {
            shell_rt.request_workarea_setup_for_topology_if_changed(None);
        }
    }

    fn detach_all(&mut self, shell_rt: &ShellRuntime) {
        SECONDARY_MENUBAR_COMPOSITORS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for (hmon, inst) in self.instances.drain() {
            clear_menubar_trigger_rects_for_monitor(hmon);
            shell_rt.unregister_secondary_menubar_handle(hmon);
            let sec_hwnd = inst.runtime.menubar_hwnd.load(Ordering::Acquire);
            unregister_menubar_appbar_hwnd(sec_hwnd);
            if let Ok(mut comp) = inst.compositor.lock() {
                comp.detach_hwnd(shell_rt);
            }
            inst.runtime.window_handle.close();
        }
    }
}

/// Lock-free / Condvar gate coordinating post-Dock-Frame-0 asynchronous service bootstrap and
/// immediate shutdown wakeups without blocking Rune's Frame-0 critical path.
struct PostFrame0Gate {
    ready: Mutex<bool>,
    cv: Condvar,
}

impl PostFrame0Gate {
    fn new() -> Self {
        Self {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn notify_ready(&self) {
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        *guard = true;
        self.cv.notify_all();
    }

    /// Blocks until Dock Frame 0 has presented (`notify_ready`) or `stop_flag` is raised.
    /// Returns `true` when ready to proceed, `false` when shutting down.
    fn wait_ready_or_stop(&self, stop_flag: &AtomicBool) -> bool {
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        while !*guard && !stop_flag.load(Ordering::Acquire) {
            guard = self.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        !stop_flag.load(Ordering::Acquire)
    }

    /// Sleeps up to `duration`, waking immediately if `stop_flag` becomes `true`.
    /// Returns `true` if the full duration elapsed, `false` if interrupted by shutdown.
    fn sleep_or_stop(&self, stop_flag: &AtomicBool, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        let mut guard = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        while !stop_flag.load(Ordering::Acquire) {
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            let rem = deadline.saturating_duration_since(now);
            let (next_guard, _) = self
                .cv
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_guard;
        }
        false
    }
}

/// Records Rune's shared DX12 `Gpu` ready instant (`t_wgpu_ready`) into [`startup_metrics`] once.
#[inline]
fn sync_wgpu_ready_metric() {
    if let Some(t) = rune::gpu_ready_instant() {
        startup_metrics::global().record_wgpu_ready_at(t);
    } else {
        startup_metrics::global().record_wgpu_ready_now();
    }
}

/// Attaches the parent terminal console on demand when CLI/diagnostic flags (`--help`, `--snap`,
/// `--benchmark-startup`, etc.) are passed to the Release `windows_subsystem = "windows"` binary.
#[inline]
fn attach_parent_console_on_demand() {
    // SAFETY: `ATTACH_PARENT_PROCESS` attaches standard handles to an invoking terminal if one
    // exists, and harmlessly returns an error when launched without a parent console or when
    // stdout/stderr are already redirected to pipes.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// RAII background services guard so all threads, hooks, hotkeys, AppBar, and Explorer
/// restoration tear down cleanly in reverse order when the Rune event loop exits.
struct LiveServices {
    stop_flag: Arc<AtomicBool>,
    runtime: Option<Arc<ShellRuntime>>,
    _watchdog: Option<ShellWatchdog>,
    _os_services_hub: Option<Arc<crate::os_services::OsServicesHub>>,
    status_thread: Option<JoinHandle<()>>,
    autohide_thread: Option<JoinHandle<()>>,
    _window_tracker: Option<Arc<WindowTracker>>,
    _tray_tracker: Option<Arc<TrayTracker>>,
    _hotkey: Option<GlobalHotkeyListener>,
    _window_cycle_hotkey: Option<GlobalHotkeyGuard>,
    _replace_listener: Option<InstanceReplaceListener>,
    _genie_hook: Option<GenieMinimizeHook>,
    _genie_actor: Option<GenieActorGuard>,
}

impl LiveServices {
    fn empty() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            runtime: None,
            _watchdog: None,
            _os_services_hub: None,
            status_thread: None,
            autohide_thread: None,
            _window_tracker: None,
            _tray_tracker: None,
            _hotkey: None,
            _window_cycle_hotkey: None,
            _replace_listener: None,
            _genie_hook: None,
            _genie_actor: None,
        }
    }
}

impl Drop for LiveServices {
    fn drop(&mut self) {
        self._watchdog.take();
        self.stop_flag.store(true, Ordering::Release);
        if let Some(rt) = self.runtime.take() {
            rt.set_os_services_hub(None);
            rt.notify_status_worker();
        }
        self._os_services_hub.take();
        if let Some(handle) = self.status_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.autohide_thread.take() {
            let _ = handle.join();
        }
    }
}

fn extract_win32_hwnd(handle: &WindowHandle) -> Option<isize> {
    handle
        .with_raw_handle(|raw| match raw.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
        })
        .ok()
        .flatten()
}

fn select_primary_display(displays: &[Display]) -> ShellWindowLayout {
    let primary = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first());
    match primary {
        Some(d) => compute_shell_layout(d.position, d.size, d.scale),
        None => compute_shell_layout((0, 0), (1920, 1080), 1.0),
    }
}

fn apply_system_status(state: &mut MenuBarState, status: &SystemStatus, locale: UiLocale) -> bool {
    let vol = status.volume_percent.unwrap_or(state.volume_percent);
    let mem = status.memory_load_percent.min(100) as u8;
    let visual_changed = state.locale != locale
        || state.battery_percent != status.battery_percent
        || state.is_charging != status.is_charging
        || state.clock_text != status.formatted_datetime;

    state.locale = locale;
    state.volume_percent = vol;
    state.is_muted = status.is_muted;
    state.battery_percent = status.battery_percent;
    state.is_charging = status.is_charging;
    state.memory_percent = mem;
    if visual_changed {
        state.clock_text = status.formatted_datetime.clone();
    }
    visual_changed
}

/// Zero-blocking Frame-0 [`MenuBarState`] builder used for live startup and secondary monitors.
///
/// Calls ONLY local `GetLocalTime` (`format_macos_datetime_localized`, `< 0.05 ms`) and leaves
/// `active_app_name` empty (cleanly rendering localized `"桌面"` / `"Desktop"`) until `WindowTracker`
/// and `spawn_status_and_media_poller` deliver live OS data asynchronously after Frame 0.
fn build_fast_initial_menubar_state(
    callbacks: MenuBarCallbacks,
    locale: UiLocale,
    icon_store: &UiIconStore,
    seeded_tray: &[TrayIconEntry],
) -> MenuBarState {
    MenuBarState {
        callbacks,
        locale,
        clock_text: format_macos_datetime_localized(locale == UiLocale::ZhCn),
        tray_items: icon_store.build_tray_items(seeded_tray),
        ..Default::default()
    }
}

fn build_initial_menubar_state(
    callbacks: MenuBarCallbacks,
    locale: UiLocale,
    icon_store: &UiIconStore,
    seeded_tray: &[TrayIconEntry],
) -> MenuBarState {
    let mut state = MenuBarState {
        callbacks,
        locale,
        tray_items: icon_store.build_tray_items(seeded_tray),
        ..Default::default()
    };
    let status = get_system_status_localized(locale == UiLocale::ZhCn);
    apply_system_status(&mut state, &status, locale);
    let fg = get_foreground_info();
    let manageable = fg.hwnd != 0 && is_manageable_foreground_window(fg.hwnd);
    if let Some((app_name, window_title)) =
        ShellRuntime::resolve_menubar_foreground_labels(&fg, false, manageable)
    {
        state.active_app_name = app_name;
        state.active_window_title = window_title;
    }
    state
}

fn build_fallback_demo_items() -> Vec<DockItemState> {
    let defs = [
        ("demo.finder", "Finder", true, true, true),
        ("demo.edge", "Microsoft Edge", true, true, false),
        ("demo.terminal", "Terminal", true, true, false),
        ("demo.code", "Visual Studio Code", true, false, false),
        ("demo.settings", "Settings", true, false, false),
    ];
    defs.into_iter()
        .map(|(id, title, pinned, running, active)| {
            let mut item = DockItemState::new(id, title);
            item.is_pinned = pinned;
            item.is_running = running;
            item.is_active = active;
            item
        })
        .collect()
}

/// Zero-blocking Frame-0 Dock entry builder using ONLY local `PinStore` + `RecentAppStore`
/// (zero `EnumWindows` / `OpenProcess` / cross-process `GetWindowTextW` on startup).
/// Live running dots and unpinned running apps arrive asynchronously from `WindowTracker` right
/// after Dock Frame 0 presents.
fn build_fast_initial_dock_entries_with_recents(
    pin_store: &PinStore,
    recent_store: &RecentAppStore,
    show_recents: bool,
) -> (Vec<DockAppEntry>, std::collections::HashSet<String>) {
    let recents = if show_recents {
        recent_store.recents()
    } else {
        &[]
    };
    let mut tracker = DockOrderTracker::default();
    let entries = tracker.merge_with_recents(
        pin_store.pins(),
        recents,
        &[],
        0,
        &std::collections::HashSet::new(),
    );
    let recent_ids: std::collections::HashSet<String> = if show_recents {
        entries
            .iter()
            .filter(|e| !e.is_pinned && !e.is_running)
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    (entries, recent_ids)
}

fn build_initial_dock_entries_with_recents(
    pin_store: &PinStore,
    recent_store: &RecentAppStore,
    show_recents: bool,
) -> (Vec<DockAppEntry>, std::collections::HashSet<String>) {
    let running = enumerate_taskbar_windows();
    let fg = get_foreground_info();
    let recents = if show_recents {
        recent_store.recents()
    } else {
        &[]
    };
    let mut tracker = DockOrderTracker::default();
    let entries = tracker.merge_with_recents(
        pin_store.pins(),
        recents,
        &running,
        fg.hwnd,
        &std::collections::HashSet::new(),
    );
    let recent_ids: std::collections::HashSet<String> = if show_recents {
        entries
            .iter()
            .filter(|e| !e.is_pinned && !e.is_running)
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    (entries, recent_ids)
}

fn dock_scene_hover(state: &mut DockState) {
    let bounds = state.current_resting_bounds();
    state.set_hover_window_x(Some(bounds.x + bounds.width * 0.5));
}

fn sample_cc_state_for_snap() -> ControlCenterState {
    ControlCenterState {
        volume_percent: 68,
        is_muted: false,
        audio_output_devices: vec![
            AudioOutputDeviceItem {
                id: "out-1".to_string(),
                name: "Studio Display 扬声器".to_string(),
                is_default: true,
            },
            AudioOutputDeviceItem {
                id: "out-2".to_string(),
                name: "AirPods Pro 2".to_string(),
                is_default: false,
            },
        ],
        sound_outputs_expanded: false,
        ethernet_adapters: vec![
            EthernetAdapterViewItem {
                interface_index: 12,
                name: "Realtek Gaming 2.5GbE".to_string(),
                friendly_name: "以太网".to_string(),
                connected: true,
                admin_enabled: true,
                link_speed_bps: 2_500_000_000,
                speed_compact: "2.5 Gbps".to_string(),
                speed_detail: "2.5 Gbps".to_string(),
                ipv4_address: Some("192.168.1.100".to_string()),
                gateway_ipv4: Some("192.168.1.1".to_string()),
                dns_servers: vec!["223.5.5.5".to_string(), "119.29.29.29".to_string()],
                dhcp_enabled: true,
            },
            EthernetAdapterViewItem {
                interface_index: 18,
                name: "USB-C 千兆有线网卡".to_string(),
                friendly_name: "以太网 2".to_string(),
                connected: false,
                admin_enabled: true,
                link_speed_bps: 0,
                speed_compact: String::new(),
                speed_detail: String::new(),
                ipv4_address: None,
                gateway_ipv4: None,
                dns_servers: Vec::new(),
                dhcp_enabled: true,
            },
        ],
        ethernet_connected: true,
        ethernet_admin_enabled: true,
        ethernet_speed_label: Some("2.5 Gbps".to_string()),
        ethernet_tun_proxy_active: true,
        ethernet_tun_proxy_name: Some("Meta".to_string()),
        wired_permission_hint: None,
        wifi_adapter_present: true,
        wifi_connected: false,
        wifi_ssid: None,
        wifi_radio_on: true,
        wifi_signal_bars: None,
        wifi_networks: vec![
            WifiNetworkViewItem {
                ssid: "Studio-5G".to_string(),
                signal_quality: 94,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA3".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 6".to_string(),
                connected: true,
                has_profile: true,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "家庭光纤-5G".to_string(),
                signal_quality: 82,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA2".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 6".to_string(),
                connected: false,
                has_profile: true,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "会议室-极速".to_string(),
                signal_quality: 76,
                signal_bars: 2,
                secured: true,
                security_tag: "WPA3".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 7".to_string(),
                connected: false,
                has_profile: false,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "Guest-Lounge".to_string(),
                signal_quality: 48,
                signal_bars: 2,
                secured: false,
                security_tag: "Open".to_string(),
                cipher_tag: "None".to_string(),
                phy_generation: "Wi-Fi 5".to_string(),
                connected: false,
                has_profile: false,
                interface_guid_u128: 1,
            },
        ],
        wifi_scanning: false,
        wifi_connecting_ssid: None,
        wifi_status_error: None,
        network_is_ethernet: true,
        network_kind: shell_ui::ControlCenterNetworkKind::Ethernet,
        bluetooth_available: true,
        bluetooth_enabled: true,
        bluetooth_name: None,
        bluetooth_paired_devices: Vec::new(),
        bluetooth_nearby_devices: Vec::new(),
        bluetooth_scanning_nearby: false,
        bluetooth_status_hint: None,
        brightness_percent: None,
        night_light_enabled: None,
        energy_saver_enabled: Some(false),
        media_title: Some("夜曲".to_string()),
        media_artist: Some("周杰伦".to_string()),
        media_is_playing: true,
        media_can_prev: true,
        media_can_next: true,
        cpu_percent: 18,
        memory_percent: 44,
        dock_auto_hide: false,
        desktop_icons_visible: true,
        reduce_motion: false,
        do_not_disturb: false,
        locale: UiLocale::ZhCn,
    }
}

fn popover_scene_cc_main(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::ControlCenter(sample_cc_state_for_snap()));
    state.snap_open_settled();
}

fn popover_scene_cc_wired(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::ControlCenter(sample_cc_state_for_snap()));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wired);
}

fn popover_scene_cc_wifi(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.wifi_connected = true;
    cc.wifi_ssid = Some("Studio-5G".to_string());
    cc.wifi_signal_bars = Some(3);
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wifi);
    state.snap_wifi_password_drawer_open("会议室-极速", "WPA3", "AES", "12345678", None);
}

fn popover_scene_menubar_network_wifi(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.wifi_connected = true;
    cc.wifi_ssid = Some("Studio-5G".to_string());
    cc.wifi_signal_bars = Some(3);
    state.open(PopoverContent::NetworkMenu(NetworkMenuState {
        active_tab: NetworkMenuTab::Wifi,
        cc,
    }));
    state.snap_open_settled();
    state.snap_wifi_password_drawer_open("会议室-极速", "WPA3", "AES", "12345678", None);
}

fn popover_scene_menubar_network_wired(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let cc = sample_cc_state_for_snap();
    state.open(PopoverContent::NetworkMenu(NetworkMenuState {
        active_tab: NetworkMenuTab::Wired,
        cc,
    }));
    state.snap_open_settled();
}

/// `--window menubar --scene battery-full-charging`: laptop plugged in and FULL (WinRT
/// `BatteryStatus::Idle`): the glyph must still show the green fill + lightning bolt.
fn menubar_scene_battery_full_charging(state: &mut MenuBarState) {
    state.battery_percent = Some(100);
    state.is_charging = true;
}

/// `--window menubar --scene battery-80-on-battery`: on battery, no charging mark.
fn menubar_scene_battery_80_on_battery(state: &mut MenuBarState) {
    state.battery_percent = Some(80);
    state.is_charging = false;
}

fn popover_scene_cc_bluetooth(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.bluetooth_paired_devices = vec![
        BluetoothDeviceViewItem {
            id: "bt-1".to_string(),
            container_id: Some("{11111111-1111-1111-1111-111111111111}".to_string()),
            name: "AirPods Pro 2".to_string(),
            is_paired: true,
            is_connected: true,
            is_audio: true,
            is_connecting: false,
            battery_percent: Some(86),
        },
        BluetoothDeviceViewItem {
            id: "bt-2".to_string(),
            container_id: Some("{22222222-2222-2222-2222-222222222222}".to_string()),
            name: "MX Master 3S".to_string(),
            is_paired: true,
            is_connected: false,
            is_audio: false,
            is_connecting: false,
            battery_percent: None,
        },
    ];
    cc.bluetooth_nearby_devices = vec![
        BluetoothDeviceViewItem {
            id: "bt-n1".to_string(),
            container_id: None,
            name: "Sony WH-1000XM5".to_string(),
            is_paired: false,
            is_connected: false,
            is_audio: true,
            is_connecting: false,
            battery_percent: None,
        },
        BluetoothDeviceViewItem {
            id: "bt-n2".to_string(),
            container_id: None,
            name: "Keychron Q1 Pro".to_string(),
            is_paired: false,
            is_connected: false,
            is_audio: false,
            is_connecting: false,
            battery_percent: None,
        },
    ];
    cc.bluetooth_scanning_nearby = true;
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Bluetooth);
}

fn shell_overlay_window_options(
    pos_px: (i32, i32),
    size_px: Option<(u32, u32)>,
    no_activate: bool,
    visible: bool,
) -> rune::ConfiguredWindowOptions {
    WindowOptions {
        transparent: true,
        borderless: true,
        always_on_top: true,
        visible,
        resizable: false,
        position: Some(pos_px),
        physical_size: size_px,
        min_size: Some((0.0, 0.0)),
        ..Default::default()
    }
    .windows(
        WindowsWindowOptions::default()
            .tool_window(true)
            .no_activate(no_activate)
            .composition_topmost(true),
    )
}

fn enqueue_volume_hud_show(
    runtime: &Arc<ShellRuntime>,
    volume_hud: &Arc<Mutex<VolumeHudController>>,
    vol: u8,
    muted: bool,
) {
    let hud_ref = Arc::clone(volume_hud);
    let rt_hud = Arc::clone(runtime);
    let shown_ms = monotonic_now_ms();
    runtime.menubar_handle.update(move |_, _| {
        if !rt_hud.is_control_center_open()
            && let Ok(mut hud) = hud_ref.lock()
        {
            hud.show(vol, muted, &rt_hud, shown_ms);
        }
    });
    runtime.wake_menubar_surface();
}

fn push_control_center_update_if_open(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if (runtime.is_control_center_open() || runtime.is_network_menu_open())
        && runtime
            .cc_ui_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        let rt_cc = Arc::clone(runtime);
        let pop_cc = Arc::clone(popovers);
        runtime.popover_handle.update(move |state, _| {
            let _stage = enter_ui_stage(UiStage::StatusApply);
            rt_cc.cc_ui_pending.store(false, Ordering::Release);
            if let Ok(mut ctrl) = pop_cc.try_lock() {
                if ctrl.is_network_menu_open() {
                    ctrl.refresh_open_network_menu_in_place_with_state(Some(state), &rt_cc);
                } else {
                    ctrl.refresh_open_control_center_in_place_with_state(
                        Some(state),
                        &rt_cc,
                        &pop_cc,
                    );
                }
            } else {
                let next_cc = build_control_center_state(&rt_cc);
                state.update_control_center(next_cc.clone());
                state.update_network_menu(next_cc);
            }
        });
    }
}

fn push_notification_center_update_if_open(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_notification_center_open() {
        let rt_nc = Arc::clone(runtime);
        let pop_nc = Arc::clone(popovers);
        runtime.popover_handle.update(move |state, _| {
            let _stage = enter_ui_stage(UiStage::StatusApply);
            if let Ok(mut ctrl) = pop_nc.try_lock() {
                ctrl.refresh_open_notification_center_in_place_with_state(
                    Some(state),
                    &rt_nc,
                    &pop_nc,
                );
            } else {
                let next_nc = crate::popovers::build_notification_center_state(&rt_nc);
                state.update_notification_center(next_nc);
            }
        });
        let rt_warm = Arc::clone(runtime);
        let pop_warm = Arc::clone(popovers);
        runtime.warm_missing_notification_icons_async(move || {
            if rt_warm.is_notification_center_open() {
                let rt_ui = Arc::clone(&rt_warm);
                let pop_ui = Arc::clone(&pop_warm);
                rt_warm.popover_handle.update(move |state, _| {
                    if let Ok(mut ctrl) = pop_ui.try_lock() {
                        ctrl.refresh_open_notification_center_in_place_with_state(
                            Some(state),
                            &rt_ui,
                            &pop_ui,
                        );
                    } else {
                        let next_nc = crate::popovers::build_notification_center_state(&rt_ui);
                        state.update_notification_center(next_nc);
                    }
                });
            }
        });
    }
}

/// Starts the event-driven [`crate::os_services::OsServicesHub`] (0 Hz idle polling for Audio,
/// Output Devices, Power, Network + Wi-Fi ACM, Bluetooth/Wi-Fi Radios, GSMTC Media, Night Light,
/// Energy Saver, Hotspot, Personalize, and UWP discovery).
fn start_os_services_hub(
    runtime: Arc<ShellRuntime>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    popovers: Arc<Mutex<PopoverController>>,
) -> Arc<crate::os_services::OsServicesHub> {
    let rt = Arc::clone(&runtime);
    let hud = Arc::clone(&volume_hud);
    let pop = Arc::clone(&popovers);
    let hub = Arc::new(crate::os_services::OsServicesHub::start(move |event| {
        match event {
            crate::os_services::OsServiceEvent::AudioChanged(evt) => {
                let prev_audio = {
                    let guard = rt
                        .last_system_status
                        .read()
                        .unwrap_or_else(|e| e.into_inner());
                    (guard.volume_percent, guard.is_muted)
                };
                if !rt.accept_polled_system_volume(evt.volume_percent, evt.muted) {
                    return;
                }
                let changed =
                    prev_audio.0 != Some(evt.volume_percent) || prev_audio.1 != evt.muted;
                if prev_audio.0.is_some() && changed && !rt.is_control_center_open() {
                    enqueue_volume_hud_show(&rt, &hud, evt.volume_percent, evt.muted);
                }
                if changed || prev_audio.0.is_none() {
                    let vol = evt.volume_percent;
                    let muted = evt.muted;
                    rt.broadcast_to_all_menubars_if(move |state| {
                        let _stage = enter_ui_stage(UiStage::StatusApply);
                        if state.volume_percent != vol || state.is_muted != muted {
                            state.volume_percent = vol;
                            state.is_muted = muted;
                            true
                        } else {
                            false
                        }
                    });
                    rt.wake_all_menubar_surfaces();
                    push_control_center_update_if_open(&rt, &pop);
                }
            }
            crate::os_services::OsServiceEvent::AudioOutputsChanged(devices) => {
                {
                    let mut guard = rt
                        .last_audio_outputs
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = devices;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::PowerChanged(pwr) => {
                let battery_pct = if pwr.has_battery {
                    pwr.battery_percent
                } else {
                    None
                };
                // Plugged in counts as "on power" for the glyph: a full battery on AC reports
                // `BatteryStatus::Idle`, yet macOS keeps the green fill + lightning bolt.
                let charging = pwr.has_battery && pwr.power_plugged_or_charging;
                {
                    let mut guard = rt
                        .last_system_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.has_battery = pwr.has_battery;
                    guard.battery_percent = battery_pct;
                    guard.is_charging = charging;
                }
                rt.broadcast_to_all_menubars_if(move |state| {
                    let _stage = enter_ui_stage(UiStage::StatusApply);
                    if state.battery_percent != battery_pct || state.is_charging != charging {
                        state.battery_percent = battery_pct;
                        state.is_charging = charging;
                        true
                    } else {
                        false
                    }
                });
                rt.wake_all_menubar_surfaces();
            }
            crate::os_services::OsServiceEvent::NetworkChanged(net) => {
                let wifi_radio_on = net.wifi_radio_on || net.wifi_connected;
                rt.last_wifi_radio_on.store(wifi_radio_on, Ordering::Release);
                {
                    let mut guard = rt
                        .last_network_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = net.clone();
                }
                {
                    let mut legacy = rt
                        .last_wifi_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    legacy.connected = net.wifi_connected;
                    legacy.has_adapter = net.has_wifi_adapter || wifi_radio_on;
                    legacy.radio_on = wifi_radio_on;
                    legacy.ssid = if net.wifi_connected {
                        net.ssid.unwrap_or_default()
                    } else {
                        String::new()
                    };
                    legacy.signal_percent = net
                        .signal_quality
                        .unwrap_or_else(|| {
                            net.signal_bars
                                .map(|b| b.saturating_mul(33).min(100))
                                .unwrap_or(0)
                        });
                }
                rt.sync_menubar_network_icon();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::EthernetChanged(eth) => {
                {
                    let mut guard = rt
                        .last_ethernet_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = eth;
                }
                rt.sync_menubar_network_icon();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::WifiNetworksChanged(nets) => {
                rt.cc_wifi_scanning.store(false, Ordering::Release);
                {
                    let mut guard = rt
                        .last_wifi_networks
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = nets;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::WifiAcmNotification(acm) => match acm {
                crate::os_services::WifiAcmEvent::ConnectionSucceeded { .. } => {
                    *rt.cc_wifi_connecting_ssid
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *rt.cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    push_control_center_update_if_open(&rt, &pop);
                }
                crate::os_services::WifiAcmEvent::ConnectionFailed {
                    profile_name,
                    message,
                    deleted_new_profile,
                    ..
                } => {
                    shell_win32::log_warn(format!(
                        "wifi connection failed profile='{profile_name}' deleted_profile={deleted_new_profile}: {message}"
                    ));
                    *rt.cc_wifi_connecting_ssid
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    let err_msg = match rt.locale() {
                        UiLocale::ZhCn => {
                            if deleted_new_profile {
                                format!("无法加入“{profile_name}”，密码可能不正确")
                            } else {
                                format!("无法连接到“{profile_name}”：{message}")
                            }
                        }
                        UiLocale::EnUs => {
                            if deleted_new_profile {
                                format!("Could not join \"{profile_name}\". Check the password and try again.")
                            } else {
                                format!("Could not join \"{profile_name}\": {message}")
                            }
                        }
                    };
                    *rt.cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(err_msg);
                    push_control_center_update_if_open(&rt, &pop);
                }
                _ => {}
            },
            crate::os_services::OsServiceEvent::BluetoothChanged(bt) => {
                {
                    let mut guard = rt
                        .last_bluetooth_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = bt;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::BluetoothDevicesChanged(snap) => {
                {
                    let mut guard = rt
                        .last_bluetooth_devices
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = snap;
                }
                rt.cc_bt_connecting_ids
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .clear();
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::BluetoothNearbyChanged(devs) => {
                {
                    let mut guard = rt
                        .last_bluetooth_nearby
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = devs;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::MediaChanged(media) => {
                {
                    let mut guard = rt
                        .last_media_playback
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = media.clone();
                }
                {
                    let mut legacy = rt
                        .last_media_status
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    legacy.has_session = media.active;
                    legacy.title = media.title;
                    legacy.artist = media.artist;
                    legacy.is_playing = media.is_playing;
                    legacy.can_prev = media.can_prev;
                    legacy.can_next = media.can_next;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::PersonalizeChanged(p) => {
                rt.apply_personalize_snapshot(p);
            }
            crate::os_services::OsServiceEvent::NightLightChanged(nl) => {
                {
                    let mut guard = rt
                        .last_night_light
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = nl;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::EnergySaverChanged(es) => {
                {
                    let mut guard = rt
                        .last_energy_saver
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = es;
                }
                push_control_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::HotspotChanged(hs) => {
                let mut guard = rt
                    .last_hotspot
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *guard = hs;
            }
            crate::os_services::OsServiceEvent::NotificationsChanged(mut notifs) => {
                crate::os_services::filter_dismissed_notifications(&mut notifs.items);
                {
                    let mut guard = rt
                        .last_notifications
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = notifs;
                }
                push_notification_center_update_if_open(&rt, &pop);
            }
            crate::os_services::OsServiceEvent::UwpAppsDiscovered(apps) => {
                rt.set_discovered_uwp_apps(apps);
            }
        }
    }));
    runtime.set_os_services_hub(Some(Arc::clone(&hub)));
    let initial_snap = hub.snapshot();
    {
        *runtime
            .last_network_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.network.clone();
        *runtime
            .last_ethernet_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.ethernet.clone();
        *runtime
            .last_bluetooth_status
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.bluetooth.clone();
        *runtime
            .last_bluetooth_devices
            .write()
            .unwrap_or_else(|e| e.into_inner()) = initial_snap.bluetooth_devices.clone();
        runtime.last_wifi_radio_on.store(
            initial_snap.network.wifi_radio_on || initial_snap.network.wifi_connected,
            Ordering::Release,
        );
    }
    runtime.sync_menubar_network_icon();
    hub.refresh_uwp_apps_async();
    hub
}

fn spawn_status_and_media_poller(
    stop_flag: Arc<AtomicBool>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("shell-app-status-ticker".into())
        .spawn(move || {
            let _com = ComGuard::init_mta();
            // Sync desktop icon visibility off the Frame-0 critical path immediately on startup.
            runtime.sync_desktop_icons_visible_from_os();

            let mut last_clock_sig: Option<(UiLocale, String)> = None;
            let mut tick_count: u64 = 0;
            while !stop_flag.load(Ordering::Acquire) {
                if tick_count == 1 {
                    runtime.refresh_brightness_only();
                } else if tick_count == 2 {
                    runtime.warm_about_pc_cache();
                }
                let locale = runtime.locale();
                let cc_open = runtime.is_control_center_open();
                let _media_woken = runtime.take_media_refresh_requested();

                if runtime.take_due_tooltip_release()
                    && runtime
                        .tooltip_release_ui_pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    let rt_tip = Arc::clone(&runtime);
                    let pop_tip = Arc::clone(&popovers);
                    runtime.popover_handle.update(move |_, _| {
                        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                        rt_tip
                            .tooltip_release_ui_pending
                            .store(false, Ordering::Release);
                        if let Ok(mut p) = pop_tip.try_lock() {
                            p.poll_deferred_release(&rt_tip);
                        }
                    });
                }

                // Lightweight local clock tick (`GetLocalTime`, < 0.05 ms; zero hardware audio,
                // battery, Wi-Fi, Bluetooth, or GSMTC polling — all driven by `OsServicesHub`).
                let formatted_datetime = format_macos_datetime_localized(locale == UiLocale::ZhCn);
                let next_clock_sig = (locale, formatted_datetime.clone());
                let clock_dirty = last_clock_sig.as_ref() != Some(&next_clock_sig);
                if clock_dirty {
                    {
                        let mut guard = runtime
                            .last_system_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.formatted_datetime = formatted_datetime;
                    }
                    if runtime
                        .status_ui_pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        last_clock_sig = Some(next_clock_sig);
                        runtime.status_ui_pending.store(false, Ordering::Release);
                        let active_locale = runtime.locale();
                        let latest = runtime
                            .last_system_status
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        runtime.broadcast_to_all_menubars_if(move |state| {
                            let _stage = enter_ui_stage(UiStage::StatusApply);
                            apply_system_status(state, &latest, active_locale)
                        });
                        runtime.wake_all_menubar_surfaces();
                    }
                }

                // On-demand lightweight CPU / Memory telemetry strictly while Control Center is
                // open (brightness is probed asynchronously per triggering `HMONITOR` on open so
                // external DDC/CI I2C buses are never hammered at 1 Hz).
                if cc_open {
                    let telemetry = get_system_status_localized(locale == UiLocale::ZhCn);
                    {
                        let mut guard = runtime
                            .last_system_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.memory_load_percent = telemetry.memory_load_percent;
                        guard.memory_used_mb = telemetry.memory_used_mb;
                        guard.memory_total_mb = telemetry.memory_total_mb;
                        guard.cpu_usage_percent = telemetry.cpu_usage_percent;
                    }
                    push_control_center_update_if_open(&runtime, &popovers);
                }

                // Every 3 seconds: check Action Center toasts (`wpndatabase.db`) via zero-I/O
                // `DirChangeWatcher` (`FindFirstChangeNotificationW`) & update Dock badges.
                if tick_count.is_multiple_of(3) {
                    runtime.refresh_action_center_badges();
                }

                // One-shot post-startup working-set trim (~4s after launch once initial GPU
                // shaders, DirectWrite tables, and background Start Menu indexing settle).
                if tick_count == 4 {
                    let _ = trim_process_working_set();
                }

                tick_count = tick_count.wrapping_add(1);
                runtime.wait_status_tick(Duration::from_millis(1000));
            }
        })
        .expect("spawn shell-app-status-ticker")
}

fn hwnd_rect_drifted(hwnd: isize, expected: (i32, i32, i32, i32)) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Some(r) = get_window_rect_px(hwnd) else {
        return false;
    };
    (r.left - expected.0).abs() > 2
        || (r.top - expected.1).abs() > 2
        || (r.right - expected.2).abs() > 2
        || (r.bottom - expected.3).abs() > 2
}

fn display_layout_needs_refresh(runtime: &ShellRuntime) -> bool {
    let menu_hwnd = runtime.menubar_hwnd();
    if menu_hwnd == 0 {
        return false;
    }
    // Derive primary and active Dock monitor geometry strictly from `MonitorTopology` + explicit
    // `active_dock_monitor` state — NEVER infer or overwrite `active_dock_monitor` from
    // `MonitorFromWindow(dock_hwnd, ...)`!
    let topo = MonitorTopology::from_descriptors(enumerate_all_monitor_metrics());
    let prev = runtime.current_layout();
    let primary_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(menu_hwnd));
    let base = compute_shell_layout_from_metrics(primary_metrics);
    if monitor_changed(&prev, &base) || hwnd_rect_drifted(menu_hwnd, prev.menubar_rect_px()) {
        return true;
    }
    let dock_hwnd = runtime.dock_hwnd();
    if dock_hwnd != 0 {
        let prev_dock = runtime.current_dock_layout();
        let active_dock_hmon = runtime.active_dock_monitor();
        if let Some(resolved) = topo.resolve_active_dock_monitor(
            active_dock_hmon,
            runtime.dock_position(),
            runtime.separate_spaces_enabled(),
        ) {
            if active_dock_hmon != 0 && resolved.hmonitor != active_dock_hmon {
                return true;
            }
            let dock_base = compute_shell_layout_from_metrics(resolved.metrics);
            if monitor_changed(&prev_dock, &dock_base) {
                return true;
            }
        }
        if hwnd_rect_drifted(dock_hwnd, prev_dock.dock_rect_px()) {
            return true;
        }
    }
    false
}

/// Synchronizes Rune/winit's cached scale factor for an overlay window when it disagrees with
/// `target_scale`. Must only be called on the UI thread with NO compositor/controller locks held.
pub(crate) fn sync_rune_window_scale(
    label: &str,
    handle: Option<&WindowHandle>,
    hwnd: isize,
    target_scale: f64,
) {
    if hwnd == 0 {
        return;
    }
    let Some(cur) = handle.and_then(WindowHandle::scale) else {
        return;
    };
    if (cur - target_scale).abs() <= 1e-3 {
        return;
    }
    let dpi = (target_scale * 96.0).round() as u32;
    log_info(format!(
        "dpi resync window={label} rune_scale={cur} target_scale={target_scale} dpi={dpi}"
    ));
    if let Err(err) = sync_window_dpi_scale(hwnd, dpi) {
        eprintln!("[shell-app] sync_window_dpi_scale({label}) failed: {err}");
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_live_display_layout(
    mb_state: &mut MenuBarState,
    hwnd: isize,
    rt_ui: &Arc<ShellRuntime>,
    mc_ui: &Arc<Mutex<MenuBarCompositorState>>,
    dc_ui: &Arc<Mutex<DockCompositorState>>,
    pop_ui: &Arc<Mutex<PopoverController>>,
    sp_ui: &Arc<Mutex<SpotlightController>>,
    apps_ui: &Arc<Mutex<AppsLauncherController>>,
    reason: &str,
) {
    let topo = rt_ui.refresh_monitor_topology(enumerate_all_monitor_metrics());
    let dock_pos = rt_ui.dock_position();
    let separate_spaces = rt_ui.separate_spaces_enabled();

    let prev_layout = rt_ui.current_layout();
    let (cur_apps, cur_dock_cfg) = {
        let guard = rt_ui.dock_entries.read().unwrap_or_else(|e| e.into_inner());
        (guard.len(), rt_ui.current_dock_layout_config(&guard))
    };
    let new_metrics = topo
        .primary()
        .map(|d| d.metrics)
        .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
    let base_layout = compute_shell_layout_from_metrics(new_metrics);
    let mon_changed = monitor_changed(&prev_layout, &base_layout);
    let new_layout = if mon_changed {
        base_layout.with_dock_layout_config(cur_apps, cur_dock_cfg)
    } else {
        prev_layout
    };
    let menubar_drift = hwnd_rect_drifted(hwnd, new_layout.menubar_rect_px());

    let cur_dock_hmon = rt_ui.active_dock_monitor();
    let resolved_dock_desc = topo.resolve_active_dock_monitor(cur_dock_hmon, dock_pos, separate_spaces);
    let next_dock_hmon = resolved_dock_desc.map_or(cur_dock_hmon, |d| d.hmonitor);
    let target_dock_metrics = resolved_dock_desc.map_or(new_metrics, |d| d.metrics);
    let prev_dock_layout = rt_ui.current_dock_layout();
    let next_dock_layout = compute_monitor_shell_layout(target_dock_metrics, cur_apps, cur_dock_cfg);
    let dock_monitor_switched = next_dock_hmon != cur_dock_hmon && next_dock_hmon != 0;
    let dock_mon_changed = dock_monitor_switched || monitor_changed(&prev_dock_layout, &next_dock_layout);
    let dock_drift = hwnd_rect_drifted(rt_ui.dock_hwnd(), next_dock_layout.dock_rect_px());

    if !mon_changed && !menubar_drift && !dock_mon_changed && !dock_drift {
        return;
    }

    if mon_changed {
        rt_ui.update_layout(new_layout);
        rt_ui.request_workarea_setup_for_topology_if_changed(None);
    }

    if dock_mon_changed || dock_drift {
        publish_live_dock_monitor_width_dip(next_dock_layout.monitor_width_dip());
        rt_ui.update_active_dock_layout(next_dock_hmon, next_dock_layout);
    }

    mb_state.window_width_dip = new_layout.menubar_size_dip.0;
    log_info(format!(
        "relayout reason={reason} mon_changed={mon_changed} menubar_drift={menubar_drift} dock_mon_changed={dock_mon_changed} dock_drift={dock_drift} dpi={} scale={} monitor_phys={:?} bar_px={:?} dock_px={:?}",
        new_metrics.dpi,
        new_metrics.scale,
        new_metrics.size_phys,
        new_layout.menubar_size_px,
        next_dock_layout.dock_size_px
    ));
    // Defer both MenuBar and Dock `SetWindowPos` + `sync_window_dpi_scale` to top-level
    // `WM_APP_STATE_UPDATED` ticks outside all Rune borrows and compositor Mutexes.
    if (mon_changed || menubar_drift)
        && let Ok(mut mc) = mc_ui.lock()
    {
        mc.enqueue_reconfigure_layout(new_layout);
    }
    if dock_mon_changed || dock_drift {
        let post_action = if dock_monitor_switched {
            Some(PendingDockPostAction::SnapHidden {
                remain_hidden: rt_ui.dock_auto_hide_enabled.load(Ordering::Acquire),
            })
        } else {
            None
        };
        enqueue_dock_reposition(
            PendingDockReposition {
                layout: next_dock_layout,
                preserve_zorder: true,
                post_action,
            },
            Some(dc_ui),
            rt_ui,
        );
    }
    if mon_changed || dock_mon_changed {
        if let Ok(mut pop) = pop_ui.lock() {
            pop.close(rt_ui);
        }
        SpotlightController::close_arc(sp_ui, rt_ui);
        if let Ok(mut apps) = apps_ui.lock() {
            apps.close(rt_ui);
        }
        let pop_sync = pop_ui.lock().ok().map(|pop| pop.window_handle_and_hwnd());
        if let Some((wh, pop_hwnd)) = pop_sync {
            sync_rune_window_scale("popover", wh.as_ref(), pop_hwnd, new_layout.scale);
        }
        let sp_sync = sp_ui.lock().ok().map(|sp| sp.window_handle_and_hwnd());
        if let Some((wh, sp_hwnd)) = sp_sync {
            sync_rune_window_scale("spotlight", wh.as_ref(), sp_hwnd, new_layout.scale);
        }
        let apps_sync = apps_ui.lock().ok().map(|a| a.window_handle_and_hwnd());
        if let Some((wh, apps_hwnd)) = apps_sync {
            sync_rune_window_scale(
                "apps_launcher",
                wh.as_ref(),
                apps_hwnd,
                next_dock_layout.scale,
            );
        }
        rt_ui.schedule_multi_monitor_reconcile();
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_dock_reposition_to_target(
    target: DisplayDescriptor,
    animate_present: bool,
    present_duration_ms: u64,
    reduce_motion: bool,
    remain_hidden_if_snap: bool,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let (app_count, dock_cfg) = {
        let guard = runtime
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        (guard.len(), runtime.current_dock_layout_config(&guard))
    };
    let next_layout = compute_monitor_shell_layout(target.metrics, app_count, dock_cfg);
    publish_live_dock_monitor_width_dip(next_layout.monitor_width_dip());
    runtime.update_active_dock_layout(target.hmonitor, next_layout);
    let next_hidden = !animate_present && remain_hidden_if_snap;
    runtime
        .dock_currently_hidden
        .store(next_hidden, Ordering::Release);
    if next_hidden {
        runtime.dock_peek_active.store(false, Ordering::Release);
    }

    if runtime.is_dock_popover_open() {
        let rt_close = Arc::clone(runtime);
        let pop_ui = Arc::clone(popovers);
        runtime.dock_handle.update(move |_, _| {
            if rt_close.is_dock_popover_open()
                && let Ok(mut ctrl) = pop_ui.try_lock()
            {
                ctrl.close(&rt_close);
            }
        });
    }

    let fade_ms = if reduce_motion { 75 } else { 0 };
    let post_action = if animate_present {
        Some(PendingDockPostAction::AnimatePresent {
            duration_ms: present_duration_ms.min(u64::from(u32::MAX)) as u32,
            fade_ms,
        })
    } else {
        Some(PendingDockPostAction::SnapHidden {
            remain_hidden: remain_hidden_if_snap,
        })
    };
    enqueue_dock_reposition(
        PendingDockReposition {
            layout: next_layout,
            preserve_zorder: true,
            post_action,
        },
        Some(dock_compositor),
        runtime,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_autohide_and_fullscreen_poller(
    stop_flag: Arc<AtomicBool>,
    runtime: Arc<ShellRuntime>,
    menubar_compositor: Arc<Mutex<MenuBarCompositorState>>,
    dock_compositor: Arc<Mutex<DockCompositorState>>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    apps_launcher: Arc<Mutex<AppsLauncherController>>,
    secondary_menubar_host: Arc<Mutex<SecondaryMenuBarHost>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    volume_hud_visible: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("shell-app-fullscreen-autohide".into())
        .spawn(move || {
            let _com = ComGuard::init_mta();
            // Pure event-driven window ecology via discrete `WindowTracker` events
            // (`EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MOVESIZEEND`, `EVENT_SYSTEM_MINIMIZESTART/END`)
            // + `>= 120 ms` coalesced single-window foreground `F11` probe (`0 Hz` EnumWindows at idle).
            const FOREGROUND_LOCATION_COOLDOWN_MS: u64 = 120;
            const CURSOR_ACTIVE_TICK_MS: u64 = 20;
            const CURSOR_IDLE_TICK_MS: u64 = 60;

            let started_at = Instant::now();
            let mut machine = DockAutoHideMachine::new();
            let mut mb_fs_machine = FullscreenTransitionMachine::new();
            let mut mb_fs_peek = FullscreenOverlayPeek::new();
            let mut dock_fs_machine = FullscreenTransitionMachine::new();
            let mut dock_fs_peek = FullscreenOverlayPeek::new();
            let mut migration_ctrl = DockMigrationController::new(runtime.active_dock_monitor());
            let mut same_mon_edge_gate = EdgeSummonGate::new();
            let mut sub_overlay_hold = SubOverlayHoldLock::new();
            let mut topmost_coalescer = TopmostReassertCoalescer::new();
            let mut fs_menubar_peeking = false;
            let mut fs_dock_peeking = false;
            let mut initial_modes_seeded = false;
            let mut last_fg_location_probe_ms: Option<u64> = None;
            let mut fg_location_tracker = ForegroundLocationTracker::new();
            let mut display_burst_until_ms: u64 = 0;
            let mut last_cursor: Option<(i32, i32)> = None;
            let mut prev_cursor_speed: Option<(i32, i32, u64)> = None;
            let mut cached_monitor_modes: BTreeMap<isize, MonitorWindowMode> = BTreeMap::new();
            let mut cached_primary_mode = MonitorWindowMode::NormalFloating;
            let mut cached_dock_mode = MonitorWindowMode::NormalFloating;
            let mut cached_primary_fs = false;
            let mut cached_dock_fs = false;
            let mut cached_fs_vec: Vec<isize> = Vec::new();
            let mut cached_fs_monitors: HashSet<isize> = HashSet::new();
            let mut cached_menubar_mode = MenuBarBackdropMode::TahoeTransparent;
            let mut was_cursor_hitting_dock = false;

            while !stop_flag.load(Ordering::Acquire) {
                let now_ms = started_at.elapsed().as_millis() as u64;

                // 0. Event-driven `WM_DISPLAYCHANGE` / `WM_DPICHANGED` relayout + DirChangeWatcher
                //    `motion_config.json` hot-reload (0 Hz Win32 syscalls when idle).
                let _ = runtime.poll_motion_config_reload();
                let display_dirty = runtime.take_display_dirty();
                if display_dirty || now_ms < display_burst_until_ms {
                    if display_dirty {
                        display_burst_until_ms = now_ms.saturating_add(1500);
                    }
                    let menu_hwnd = runtime.menubar_hwnd();
                    if menu_hwnd != 0 && display_layout_needs_refresh(&runtime) {
                        display_burst_until_ms = now_ms.saturating_add(1500);
                        let rt_ui = Arc::clone(&runtime);
                        let mc_ui = Arc::clone(&menubar_compositor);
                        let dc_ui = Arc::clone(&dock_compositor);
                        let pop_ui = Arc::clone(&popovers);
                        let sp_ui = Arc::clone(&spotlight);
                        let apps_ui = Arc::clone(&apps_launcher);
                        runtime.menubar_handle.update(move |mb_state, _| {
                            let _stage = enter_ui_stage(UiStage::DisplayChange);
                            apply_live_display_layout(
                                mb_state,
                                menu_hwnd,
                                &rt_ui,
                                &mc_ui,
                                &dc_ui,
                                &pop_ui,
                                &sp_ui,
                                &apps_ui,
                                "wm_display_burst",
                            );
                        });
                    }
                }

                // Keep Option/Alt live for open popovers and Clock DND.
                if runtime.is_popover_open() || runtime.is_option_alt_held() {
                    runtime.set_option_alt_held(is_alt_key_down());
                }

                // Cancel active Dock drag immediately if Escape is pressed (Dock uses
                // WS_EX_NOACTIVATE so WM_KEYDOWN is not routed to the Dock HWND).
                if runtime.is_dock_drag_active() && is_escape_key_down() {
                    runtime.cancel_active_dock_drag();
                }

                // Wake idle 0-FPS primary Dock once a 400 ms debounced multi-monitor reconcile
                // comes due (strictly 1 atomic Acquire load when nothing is pending).
                let pending_mm_reconcile = runtime.has_pending_multi_monitor_reconcile();
                if pending_mm_reconcile
                    && runtime.has_due_multi_monitor_reconcile(monotonic_now_ms())
                {
                    runtime.dock_handle.wake();
                    runtime.wake_dock_surface();
                }

                // Clear Tahoe mini Volume HUD immediately on expiry (atomic clear & hide; no
                // 250ms translucent fade-out leaving an empty glass box).
                let hud_visible = volume_hud_visible.load(Ordering::Acquire);
                if hud_visible {
                    let now_mono = monotonic_now_ms();
                    let hud_ref = Arc::clone(&volume_hud);
                    runtime.menubar_handle.update_if(move |state, _| {
                        let expired = now_mono >= state.volume_hud_deadline_ms
                            || !state.tick_volume_hud(now_mono);
                        if expired {
                            state.volume_hud_deadline_ms = 0;
                            if let Ok(mut hud) = hud_ref.lock() {
                                hud.hide();
                            }
                            true
                        } else {
                            false
                        }
                    });
                }

                let layout = runtime.current_layout();
                let monitor = layout.monitor_bounds_px();
                let primary_scale = (layout.scale as f32).max(0.5);
                let dock_layout = runtime.current_dock_layout();
                let dock_scale = (dock_layout.scale as f32).max(0.5);
                let app_count = runtime.dock_entries.read().map(|g| g.len()).unwrap_or(0);
                let dock_metrics = dock_layout.dock_scale_metrics();
                let resting_pill = compute_dock_pill_bounds_for_layout_with_metrics(
                    dock_layout.dock_size_dip.0,
                    dock_layout.dock_size_dip.1,
                    app_count,
                    &dock_layout.dock_layout_config,
                    &dock_metrics,
                );

                let cursor_opt = sync_cursor_screen_point();
                let motion_cfg = runtime.current_motion_config();
                let wake_dwell_ms = u64::from(motion_cfg.measured.dock_autohide_delay_ms);
                let mb_fs_exit_delay_ms = if runtime.effective_reduce_motion() {
                    0
                } else {
                    u64::from(motion_cfg.measured.menubar_fullscreen_exit_delay_ms)
                };
                let reduce_motion = runtime.effective_reduce_motion();
                let user_auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
                let raw_mouse_dy_px = runtime.take_raw_mouse_dy_px();
                let raw_mouse_is_absolute = runtime.raw_mouse_is_absolute();
                let mouse_button_down = is_any_mouse_button_down();
                let window_movesize_active = is_window_movesize_active();
                let (dock_horiz_speed_dip_per_sec, dock_vert_speed_dip_per_sec) =
                    match (cursor_opt, prev_cursor_speed) {
                        (Some(curr_px), Some((px, py, pms))) => {
                            let (vx, vy) = compute_cursor_velocity_dip_per_sec(
                                (px, py),
                                pms,
                                curr_px,
                                now_ms,
                                dock_scale.max(0.5),
                            );
                            (vx.abs(), vy)
                        }
                        _ => (0.0, 0.0),
                    };
                if let Some((cx, cy)) = cursor_opt {
                    prev_cursor_speed = Some((cx, cy, now_ms));
                }

                // 1. Read-only 6-gate per-HMONITOR Win11 window ecology strictly on discrete
                //    low-frequency events (`EVENT_SYSTEM_FOREGROUND`, `EVENT_SYSTEM_MOVESIZEEND`,
                //    `EVENT_SYSTEM_MINIMIZESTART/END`, `WM_DISPLAYCHANGE`) + `>= 120 ms` coalesced
                //    single-window foreground `F11` rect probe (0 EnumWindows at idle!).
                let dirty = runtime.take_window_event_dirty();
                let discrete_due = !initial_modes_seeded || dirty || display_dirty;
                let mut modes_refreshed = false;

                if discrete_due {
                    initial_modes_seeded = true;
                    last_fg_location_probe_ms = Some(now_ms);
                    let _ = take_foreground_location_dirty();
                    let own_hwnds = runtime.own_hwnds_vec();
                    let mode_map = query_monitor_window_modes(&own_hwnds);
                    let fs_vec: Vec<isize> = mode_map
                        .iter()
                        .filter_map(|(&hmon, &mode)| mode.is_fullscreen().then_some(hmon))
                        .collect();
                    cached_fs_monitors = fs_vec.iter().copied().collect();
                    runtime.set_fullscreen_monitors(fs_vec.clone());
                    runtime.set_monitor_window_modes(&mode_map);
                    cached_fs_vec = fs_vec;
                    cached_monitor_modes = mode_map;

                    let focus_hmon = query_active_focus_monitor(&own_hwnds, cursor_opt);
                    if focus_hmon != 0 {
                        runtime.set_active_focus_monitor(focus_hmon);
                    }
                    fg_location_tracker.seed_focus_monitor(focus_hmon);
                    modes_refreshed = true;
                } else if is_foreground_location_dirty()
                    && last_fg_location_probe_ms.is_none_or(|prev| {
                        now_ms.saturating_sub(prev) >= FOREGROUND_LOCATION_COOLDOWN_MS
                    })
                    && take_foreground_location_dirty()
                {
                    last_fg_location_probe_ms = Some(now_ms);
                    let own_hwnds = runtime.own_hwnds_vec();
                    if let Some((fg_hwnd, fg_hmon, next_mode)) =
                        probe_foreground_window_mode(&own_hwnds)
                    {
                        runtime.set_active_focus_monitor(fg_hmon);
                        match fg_location_tracker.on_probe(fg_hwnd, fg_hmon, next_mode) {
                            ForegroundLocationUpdate::SingleMonitor { hmonitor, mode } => {
                                if cached_monitor_modes.get(&hmonitor).copied() != Some(mode) {
                                    cached_monitor_modes.insert(hmonitor, mode);
                                    if mode.is_fullscreen() {
                                        cached_fs_monitors.insert(hmonitor);
                                        if !cached_fs_vec.contains(&hmonitor) {
                                            cached_fs_vec.push(hmonitor);
                                        }
                                    } else {
                                        cached_fs_monitors.remove(&hmonitor);
                                        cached_fs_vec.retain(|&m| m != hmonitor);
                                    }
                                    runtime.update_single_monitor_window_mode(hmonitor, mode);
                                    modes_refreshed = true;
                                }
                            }
                            ForegroundLocationUpdate::RelocatedAcrossMonitors { .. } => {
                                let mode_map = query_monitor_window_modes(&own_hwnds);
                                let fs_vec: Vec<isize> = mode_map
                                    .iter()
                                    .filter_map(|(&hmon, &mode)| {
                                        mode.is_fullscreen().then_some(hmon)
                                    })
                                    .collect();
                                cached_fs_monitors = fs_vec.iter().copied().collect();
                                runtime.set_fullscreen_monitors(fs_vec.clone());
                                runtime.set_monitor_window_modes(&mode_map);
                                cached_fs_vec = fs_vec;
                                cached_monitor_modes = mode_map;
                                modes_refreshed = true;
                            }
                        }
                    }
                }

                if modes_refreshed {
                    let primary_hmon = runtime.primary_monitor_id();
                    let dock_hmon = runtime.active_dock_monitor();
                    let primary_mode = cached_monitor_modes
                        .get(&primary_hmon)
                        .copied()
                        .unwrap_or_else(|| {
                            if primary_hmon == 0 {
                                cached_monitor_modes
                                    .values()
                                    .copied()
                                    .find(|m| m.is_fullscreen())
                                    .unwrap_or(MonitorWindowMode::NormalFloating)
                            } else {
                                MonitorWindowMode::NormalFloating
                            }
                        });
                    cached_primary_mode = primary_mode;
                    cached_dock_mode = cached_monitor_modes
                        .get(&dock_hmon)
                        .copied()
                        .unwrap_or(primary_mode);
                    cached_primary_fs = primary_mode.is_fullscreen();
                    cached_dock_fs = cached_dock_mode.is_fullscreen();

                    let desired_menubar_mode = resolve_menubar_backdrop_mode(
                        primary_mode,
                        primary_mode,
                        runtime.effective_reduce_transparency(),
                    );
                    if desired_menubar_mode != cached_menubar_mode {
                        cached_menubar_mode = desired_menubar_mode;
                        runtime.menubar_handle.update_if(move |state, _| {
                            if state.backdrop_mode != desired_menubar_mode {
                                state.backdrop_mode = desired_menubar_mode;
                                true
                            } else {
                                false
                            }
                        });
                        if let Ok(comp) = menubar_compositor.lock() {
                            let _ = comp.post_state_updated();
                        }
                    }
                }

                // Coalesce bursts of `EVENT_SYSTEM_FOREGROUND` / `EVENT_SYSTEM_MINIMIZESTART` /
                // `EVENT_SYSTEM_MINIMIZEEND` arriving within `< 16 ms` into a single topmost check.
                // Each call passes through `shell_compositor::needs_topmost_raise` (`0` SetWindowPos
                // when already above all non-Topmost external windows).
                if take_external_foreground_zorder_dirty() || dirty {
                    topmost_coalescer.note_event(now_ms);
                }
                if topmost_coalescer.take_due(now_ms) {
                    reassert_non_fullscreen_menubars_topmost(&runtime);
                    keep_open_popover_above_dock(&runtime);
                }

                let effective_smart_dodge = runtime.dodge_maximized_enabled.load(Ordering::Acquire)
                    && motion_cfg.tunables.dock_maximized_policy == MaximizedDockPolicy::SmartDodge;
                let cached_should_dodge = cached_dock_fs
                    || (effective_smart_dodge
                        && cached_dock_mode == MonitorWindowMode::Win11MaximizedOrBottomSnap);
                runtime
                    .dock_dodge_active
                    .store(cached_should_dodge, Ordering::Release);
                let _ = (&dock_metrics, &resting_pill, &monitor);

                // 2. Primary MenuBar fullscreen suspension (with 25 ms exit follow delay) & 2 DIP top-edge peek.
                for event in mb_fs_machine.update_with_show_delay(
                    now_ms,
                    cached_primary_fs,
                    mb_fs_exit_delay_ms,
                ) {
                    match event {
                        FullscreenTransitionEvent::BeginHide => {
                            fs_menubar_peeking = false;
                            mb_fs_peek.reset();
                            let pop_fs = Arc::clone(&popovers);
                            let rt_fs = Arc::clone(&runtime);
                            runtime.popover_handle.update(move |state, _| {
                                if !rt_fs.is_dock_popover_open()
                                    && let Ok(mut pop) = pop_fs.lock()
                                {
                                    pop.close_with_state(state, &rt_fs);
                                }
                            });
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                state.set_fullscreen_hidden(true);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.begin_fullscreen_hide();
                                }
                            });
                        }
                        FullscreenTransitionEvent::FinishHide => {
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |_state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.finish_fullscreen_hide();
                                }
                            });
                        }
                        FullscreenTransitionEvent::BeginShow => {
                            mb_fs_peek.reset();
                            fs_menubar_peeking = false;
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.begin_fullscreen_show();
                                }
                                state.set_fullscreen_hidden(false);
                            });
                        }
                        FullscreenTransitionEvent::FinishShow => {
                            let menu_comp_ui = Arc::clone(&menubar_compositor);
                            runtime.menubar_handle.update(move |_state, _| {
                                let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                if let Ok(mut comp) = menu_comp_ui.lock() {
                                    comp.finish_fullscreen_show();
                                }
                            });
                        }
                    }
                }
                if cached_primary_fs && !mb_fs_machine.is_transitioning() {
                    let cursor_at_top_2dip = cursor_opt.is_some_and(|pt| {
                        is_cursor_at_top_wake_edge(
                            pt,
                            monitor.left,
                            monitor.right,
                            monitor.top,
                            primary_scale,
                        )
                    });
                    let cursor_in_menubar = fs_menubar_peeking
                        && cursor_opt.is_some_and(|(cx, cy)| {
                            cx >= monitor.left
                                && cx < monitor.right
                                && cy >= monitor.top
                                && cy <= monitor.top + layout.menubar_height_px() + 4
                        });
                    let primary_hmon = runtime.primary_monitor_id();
                    let primary_popover_open = runtime.is_menubar_popover_open()
                        && (primary_hmon == 0 || runtime.active_focus_monitor() == primary_hmon);
                    let peek_dec = mb_fs_peek.update(FullscreenOverlayPeekInput {
                        now_ms,
                        is_fullscreen: true,
                        cursor_at_top_2dip,
                        cursor_in_menubar,
                        menubar_popover_open: primary_popover_open,
                        cursor_at_bottom_4dip: false,
                        cursor_in_dock: false,
                        dock_popover_open: false,
                        dock_autohide_delay_ms: wake_dwell_ms,
                    });
                    if peek_dec.show_menubar_overlay != fs_menubar_peeking {
                        fs_menubar_peeking = peek_dec.show_menubar_overlay;
                        let show = fs_menubar_peeking;
                        let mb_hwnd = runtime.menubar_hwnd();
                        let mc_ui = Arc::clone(&menubar_compositor);
                        runtime.menubar_handle.update(move |state, _| {
                            state.set_fullscreen_hidden(!show);
                            if let Ok(mut comp) = mc_ui.lock() {
                                if show {
                                    comp.begin_fullscreen_show();
                                    comp.finish_fullscreen_show();
                                } else {
                                    comp.finish_fullscreen_hide();
                                }
                            }
                            if show && mb_hwnd != 0 {
                                let _ = ensure_menubar_overlay_topmost_interactive(mb_hwnd);
                            }
                        });
                    }
                }

                // 3. Cross-monitor singleton Dock summon & hot-unplug migration controller.
                let topology = runtime.current_monitor_topology();
                let rt_active_dock = runtime.active_dock_monitor();
                if !migration_ctrl.is_migrating()
                    && rt_active_dock != 0
                    && rt_active_dock != migration_ctrl.active_dock_monitor()
                {
                    migration_ctrl = DockMigrationController::new(rt_active_dock);
                }
                let edge_cfg = EdgeSummonConfig {
                    max_horizontal_sweep_dip_per_sec: 500.0,
                    autohide_overpush_dip: motion_cfg.tunables.dock_autohide_overpush_dip,
                    autohide_touch_ms: u64::from(motion_cfg.tunables.dock_autohide_touch_ms),
                    autohide_static_dwell_ms: u64::from(
                        motion_cfg.tunables.dock_autohide_static_dwell_ms,
                    ),
                    cross_monitor_overpush_dip: motion_cfg.tunables.dock_monitor_overpush_dip,
                    cross_monitor_overpush_max_ms: 80,
                    cross_monitor_static_dwell_ms: u64::from(
                        motion_cfg.tunables.dock_monitor_summon_dwell_ms,
                    ),
                    fullscreen_overpush_dip: motion_cfg.tunables.dock_fullscreen_overpush_dip,
                    fullscreen_static_dwell_ms: u64::from(
                        motion_cfg.measured.dock_fullscreen_peek_delay_ms,
                    ),
                };
                let mig_cfg = DockMigrationConfig {
                    edge: runtime.dock_position(),
                    separate_spaces: runtime.separate_spaces_enabled(),
                    summon_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_summon_dwell_ms),
                    fullscreen_summon_dwell_ms: u64::from(
                        motion_cfg.measured.dock_fullscreen_peek_delay_ms,
                    ),
                    push_threshold_px: motion_cfg.tunables.dock_monitor_push_threshold_px as i32,
                    push_dwell_ms: u64::from(motion_cfg.tunables.dock_monitor_push_dwell_ms),
                    overpush_threshold_dip: motion_cfg.tunables.dock_monitor_overpush_dip,
                    overpush_window_ms: 80,
                    fullscreen_overpush_threshold_dip: motion_cfg
                        .tunables
                        .dock_fullscreen_overpush_dip,
                    max_horizontal_sweep_dip_per_sec: 500.0,
                    retract_ms: u64::from(motion_cfg.tunables.dock_monitor_retract_ms),
                    present_ms: u64::from(motion_cfg.tunables.dock_monitor_present_ms),
                    reduce_motion,
                    reduce_motion_fade_ms: 75,
                };
                let mig_input = DockMigrationInput {
                    now_ms,
                    cursor_px: cursor_opt,
                    raw_mouse_dy_px,
                    raw_mouse_is_absolute,
                    mouse_button_down,
                    window_movesize_active,
                    dock_currently_visible: !runtime.dock_currently_hidden.load(Ordering::Acquire),
                    fullscreen_monitors: &cached_fs_vec,
                };
                for action in migration_ctrl.tick(&topology, &mig_cfg, mig_input) {
                    match action {
                        DockMigrationAction::CloseTransientOverlays => {
                            runtime.cancel_active_dock_drag();
                            let rt_close = Arc::clone(&runtime);
                            let pop_close = Arc::clone(&popovers);
                            let apps_close = Arc::clone(&apps_launcher);
                            runtime.dock_handle.update(move |_, _| {
                                if let Ok(mut ctrl) = pop_close.try_lock()
                                    && rt_close.is_dock_popover_open()
                                {
                                    ctrl.close(&rt_close);
                                }
                                if let Ok(mut apps) = apps_close.try_lock()
                                    && apps.is_open()
                                {
                                    apps.close(&rt_close);
                                }
                            });
                        }
                        DockMigrationAction::BeginRetractOld { duration_ms, .. } => {
                            runtime.dock_currently_hidden.store(true, Ordering::Release);
                            runtime.dock_peek_active.store(false, Ordering::Release);
                            let dc_ui = Arc::clone(&dock_compositor);
                            runtime.dock_handle.update(move |state, _| {
                                state.start_migration_retract(duration_ms as u32);
                                if let Ok(mut dc) = dc_ui.lock() {
                                    dc.set_auto_hidden(true);
                                }
                            });
                            runtime.wake_dock_surface();
                        }
                        DockMigrationAction::RepositionToMonitor {
                            target,
                            animate_present,
                            present_duration_ms,
                            reduce_motion: act_rm,
                        } => {
                            dock_fs_machine = FullscreenTransitionMachine::new();
                            dock_fs_peek.reset();
                            fs_dock_peeking = false;
                            machine.reset_peek();
                            let target_is_fs = cached_fs_monitors.contains(&target.hmonitor);
                            cached_dock_fs = target_is_fs;
                            runtime.fullscreen_active.store(target_is_fs, Ordering::Release);
                            let remain_hidden = user_auto_hide || target_is_fs;
                            if animate_present && user_auto_hide && !target_is_fs {
                                // Prime `DockAutoHideMachine` peek immediately on summoned presentation.
                                let _ = machine.update_with_delay(
                                    DockAutoHideInput {
                                        now_ms,
                                        user_auto_hide: true,
                                        should_dodge_windows: false,
                                        cursor_at_bottom_edge: true,
                                        cursor_in_expanded_dock: true,
                                        dock_popover_open: false,
                                    },
                                    0,
                                );
                            } else if animate_present && target_is_fs {
                                fs_dock_peeking = true;
                                let _ = dock_fs_peek.update(FullscreenOverlayPeekInput {
                                    now_ms,
                                    is_fullscreen: true,
                                    cursor_at_top_2dip: false,
                                    cursor_in_menubar: false,
                                    menubar_popover_open: false,
                                    cursor_at_bottom_4dip: true,
                                    cursor_in_dock: true,
                                    dock_popover_open: false,
                                    dock_autohide_delay_ms: 0,
                                });
                            }
                            dispatch_dock_reposition_to_target(
                                target,
                                animate_present,
                                present_duration_ms,
                                act_rm,
                                remain_hidden,
                                &runtime,
                                &dock_compositor,
                                &popovers,
                            );
                        }
                        DockMigrationAction::FinishPresent { .. } => {}
                    }
                }

                // Refresh active Dock monitor geometry after possible migration reposition above.
                let dock_layout = runtime.current_dock_layout();
                let dock_monitor = dock_layout.monitor_bounds_px();
                let dock_scale = (dock_layout.scale as f32).max(0.5);
                let dock_metrics = dock_layout.dock_scale_metrics();
                let resting_pill = compute_dock_pill_bounds_for_layout_with_metrics(
                    dock_layout.dock_size_dip.0,
                    dock_layout.dock_size_dip.1,
                    app_count,
                    &dock_layout.dock_layout_config,
                    &dock_metrics,
                );
                let anim_x_span = runtime.dock_anim_x_span_dip(resting_pill);
                let expanded_keep_open = compute_expanded_dock_keep_open_rect_px(
                    dock_layout.dock_pos_px,
                    dock_monitor.bottom,
                    resting_pill,
                    anim_x_span,
                    dock_scale,
                );

                let dock_popover_open = runtime.is_dock_popover_open();
                let dock_drag_active = runtime.is_dock_drag_active();
                let apps_launcher_open = apps_launcher.try_lock().is_ok_and(|a| a.is_open());
                let hold_probe_needed = !runtime.dock_currently_hidden.load(Ordering::Acquire)
                    || sub_overlay_hold.is_holding()
                    || dock_popover_open
                    || apps_launcher_open;
                let native_or_tray_open = hold_probe_needed && is_native_popup_menu_open();
                let dock_hold_visible = sub_overlay_hold.update(
                    now_ms,
                    dock_popover_open || apps_launcher_open || native_or_tray_open,
                    u64::from(motion_cfg.tunables.dock_sub_overlay_hold_grace_ms),
                );
                let active_dock_hmon = runtime.active_dock_monitor();
                let exposed_dock_bottom = cursor_opt.is_some_and(|(cx, _)| {
                    active_dock_hmon == 0 || topology.is_exposed_bottom_edge(active_dock_hmon, cx)
                });
                let in_covered_dock_seam = cursor_opt.is_some_and(|pt| {
                    active_dock_hmon != 0
                        && !exposed_dock_bottom
                        && topology.is_cursor_in_monitor_covered_seam(active_dock_hmon, pt)
                });
                let seam_recall_cfg = CoveredSeamRecallConfig::default();

                // 4. Singleton Dock fullscreen suspension & dual-channel bottom-edge peek on `active_dock_monitor`.
                let mut any_active_motion = migration_ctrl.is_migrating()
                    || mb_fs_machine.has_delayed_show()
                    || mb_fs_machine.is_transitioning();
                if !migration_ctrl.is_migrating() {
                    for event in dock_fs_machine.update(now_ms, cached_dock_fs) {
                        match event {
                            FullscreenTransitionEvent::BeginHide => {
                                runtime.fullscreen_active.store(true, Ordering::Release);
                                dock_fs_peek.reset();
                                fs_dock_peeking = false;
                                machine.reset_peek();
                                runtime.dock_peek_active.store(false, Ordering::Release);
                                let pop_fs = Arc::clone(&popovers);
                                let rt_fs = Arc::clone(&runtime);
                                runtime.popover_handle.update(move |state, _| {
                                    if rt_fs.is_dock_popover_open()
                                        && let Ok(mut pop) = pop_fs.lock()
                                    {
                                        pop.close_with_state(state, &rt_fs);
                                    }
                                });
                                runtime.dock_currently_hidden.store(true, Ordering::Release);
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    state.cancel_drag();
                                    state.set_auto_hidden(true);
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        comp.set_auto_hidden(true);
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishHide => {
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    state.cancel_drag();
                                    state.snap_auto_hidden(true);
                                    let resting = state.current_resting_bounds();
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        comp.set_fullscreen_hidden(true, true, resting);
                                    }
                                });
                            }
                            FullscreenTransitionEvent::BeginShow => {
                                runtime.fullscreen_active.store(false, Ordering::Release);
                                dock_fs_peek.reset();
                                fs_dock_peeking = false;
                                let dock_remain_hidden = user_auto_hide || cached_should_dodge;
                                runtime
                                    .dock_currently_hidden
                                    .store(dock_remain_hidden, Ordering::Release);
                                let dock_comp_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let _stage = enter_ui_stage(UiStage::WindowLifecycle);
                                    let resting = state.current_resting_bounds();
                                    let mut was_os_hidden = true;
                                    if let Ok(mut comp) = dock_comp_ui.lock() {
                                        was_os_hidden = comp.is_fullscreen_hidden();
                                        comp.set_fullscreen_hidden(false, true, resting);
                                    }
                                    if dock_remain_hidden {
                                        state.snap_auto_hidden(true);
                                    } else {
                                        if was_os_hidden {
                                            state.snap_auto_hidden(true);
                                        }
                                        state.set_auto_hidden(false);
                                        if let Ok(mut comp) = dock_comp_ui.lock() {
                                            comp.set_auto_hidden(false);
                                        }
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishShow => {}
                        }
                    }

                    if cached_dock_fs || dock_fs_machine.target_fullscreen() {
                        if cached_dock_fs && !dock_fs_machine.is_transitioning() {
                            let at_bottom_4dip = cursor_opt.is_some_and(|pt| {
                                is_cursor_at_bottom_wake_edge(
                                    pt,
                                    dock_monitor.left,
                                    dock_monitor.right,
                                    dock_monitor.bottom,
                                    dock_scale,
                                )
                            });
                            let gate_res = if fs_dock_peeking {
                                same_mon_edge_gate.reset();
                                None
                            } else {
                                Some(same_mon_edge_gate.update_with_seam(
                                    &edge_cfg,
                                    &seam_recall_cfg,
                                    EdgeSummonSeamInput {
                                        base: EdgeSummonInput {
                                            now_ms,
                                            scenario: EdgeSummonScenario::FullscreenPeek,
                                            at_bottom_edge: at_bottom_4dip,
                                            exposed_bottom_edge: exposed_dock_bottom,
                                            mouse_button_down,
                                            window_movesize_active,
                                            horizontal_speed_dip_per_sec:
                                                dock_horiz_speed_dip_per_sec,
                                            raw_mouse_dy_px,
                                            raw_mouse_is_absolute,
                                            dpi_scale: dock_scale,
                                        },
                                        in_covered_seam_band: in_covered_dock_seam,
                                        vertical_speed_dip_per_sec: dock_vert_speed_dip_per_sec,
                                    },
                                ))
                            };
                            let cursor_at_bottom_4dip =
                                gate_res.map_or(at_bottom_4dip && exposed_dock_bottom, |r| {
                                    r.triggered
                                });
                            let cursor_in_dock = fs_dock_peeking
                                && cursor_opt.is_some_and(|(cx, cy)| {
                                    expanded_keep_open.contains_point(cx, cy)
                                });

                            let peek_dec = dock_fs_peek.update(FullscreenOverlayPeekInput {
                                now_ms,
                                is_fullscreen: true,
                                cursor_at_top_2dip: false,
                                cursor_in_menubar: false,
                                menubar_popover_open: false,
                                cursor_at_bottom_4dip,
                                cursor_in_dock,
                                dock_popover_open: dock_hold_visible || dock_drag_active,
                                dock_autohide_delay_ms: 0,
                            });

                            if peek_dec.show_dock_overlay != fs_dock_peeking {
                                fs_dock_peeking = peek_dec.show_dock_overlay;
                                let show = fs_dock_peeking;
                                runtime.dock_currently_hidden.store(!show, Ordering::Release);
                                runtime.dock_peek_active.store(show, Ordering::Release);
                                if !show {
                                    runtime.set_dock_drag_active(false);
                                    runtime.set_dock_drag_click_suppressed(false);
                                }
                                let dc_ui = Arc::clone(&dock_compositor);
                                runtime.dock_handle.update(move |state, _| {
                                    let resting = state.current_resting_bounds();
                                    if show {
                                        state.snap_auto_hidden(true);
                                        state.set_auto_hidden(false);
                                        if let Ok(mut comp) = dc_ui.lock() {
                                            comp.set_fullscreen_hidden(false, false, resting);
                                            comp.set_auto_hidden(false);
                                        }
                                    } else {
                                        state.cancel_drag();
                                        state.snap_auto_hidden(true);
                                        if let Ok(mut comp) = dc_ui.lock() {
                                            comp.set_fullscreen_hidden(true, true, resting);
                                        }
                                    }
                                });
                            }

                            let dock_hwnd = runtime.dock_hwnd();
                            if dock_hwnd != 0 {
                                let hits = fs_dock_peeking
                                    && (dock_drag_active
                                        || cursor_opt.is_some_and(|(cx, cy)| {
                                            runtime.dock_hit_contains_screen_point(cx, cy)
                                        }));
                                let want_ct = !hits;
                                if runtime.should_apply_dock_click_through(want_ct) {
                                    let _ = sync_window_click_through_ex_style(dock_hwnd, want_ct);
                                }
                            }
                        }

                        if dock_fs_machine.is_transitioning() || fs_dock_peeking || dock_drag_active {
                            any_active_motion = true;
                        }
                    } else {
                        // Normal Smart Auto-Hide / Maximized SmartDodge & Dual-Channel Bottom-Edge Peek.
                        let strip_2dip_px = (2.0 * dock_scale).round().max(1.0) as i32;
                        let at_bottom_2dip = cursor_opt.is_some_and(|(cx, cy)| {
                            cx >= dock_monitor.left
                                && cx < dock_monitor.right
                                && cy >= dock_monitor.bottom - strip_2dip_px
                                && cy <= dock_monitor.bottom
                        });
                        let cursor_at_bottom_edge = if runtime
                            .dock_currently_hidden
                            .load(Ordering::Acquire)
                        {
                            same_mon_edge_gate
                                .update_with_seam(
                                    &edge_cfg,
                                    &seam_recall_cfg,
                                    EdgeSummonSeamInput {
                                        base: EdgeSummonInput {
                                            now_ms,
                                            scenario: EdgeSummonScenario::AutoHideOrDodge,
                                            at_bottom_edge: at_bottom_2dip,
                                            exposed_bottom_edge: exposed_dock_bottom,
                                            mouse_button_down,
                                            window_movesize_active,
                                            horizontal_speed_dip_per_sec:
                                                dock_horiz_speed_dip_per_sec,
                                            raw_mouse_dy_px,
                                            raw_mouse_is_absolute,
                                            dpi_scale: dock_scale,
                                        },
                                        in_covered_seam_band: in_covered_dock_seam,
                                        vertical_speed_dip_per_sec: dock_vert_speed_dip_per_sec,
                                    },
                                )
                                .triggered
                        } else {
                            same_mon_edge_gate.reset();
                            at_bottom_2dip && exposed_dock_bottom
                        };
                        let cursor_in_expanded_dock = cursor_opt
                            .is_some_and(|(cx, cy)| expanded_keep_open.contains_point(cx, cy));

                        let decision = machine.update_with_delay(
                            DockAutoHideInput {
                                now_ms,
                                user_auto_hide,
                                should_dodge_windows: cached_should_dodge,
                                cursor_at_bottom_edge,
                                cursor_in_expanded_dock,
                                dock_popover_open: dock_hold_visible || dock_drag_active,
                            },
                            0,
                        );
                        runtime
                            .dock_peek_active
                            .store(decision.dock_peek_active, Ordering::Release);

                        let currently_hidden =
                            runtime.dock_currently_hidden.load(Ordering::Acquire);
                        if decision.should_hide != currently_hidden {
                            runtime
                                .dock_currently_hidden
                                .store(decision.should_hide, Ordering::Release);
                            let next_hidden = decision.should_hide;
                            if next_hidden {
                                runtime.set_dock_drag_active(false);
                                runtime.set_dock_drag_click_suppressed(false);
                            }
                            let dock_comp_ui = Arc::clone(&dock_compositor);
                            let suppress_topmost = cached_dock_mode.is_exclusive_d3d();
                            runtime.dock_handle.update(move |state, _| {
                                let _stage = enter_ui_stage(UiStage::DockSync);
                                if next_hidden {
                                    state.cancel_drag();
                                }
                                state.set_auto_hidden(next_hidden);
                                if let Ok(mut comp) = dock_comp_ui.lock() {
                                    comp.set_auto_hidden_with_topmost(
                                        next_hidden,
                                        !suppress_topmost,
                                    );
                                }
                            });
                        }

                        let dock_hwnd = runtime.dock_hwnd();
                        let cursor_hits_dock = if dock_hwnd != 0 {
                            !decision.should_hide
                                && (dock_drag_active
                                    || cursor_opt.is_some_and(|(cx, cy)| {
                                        runtime.dock_hit_contains_screen_point(cx, cy)
                                    }))
                        } else {
                            false
                        };
                        if dock_hwnd != 0 {
                            let want_click_through = !cursor_hits_dock;
                            if runtime.should_apply_dock_click_through(want_click_through) {
                                let _ =
                                    sync_window_click_through_ex_style(dock_hwnd, want_click_through);
                            }
                        }
                        if !was_cursor_hitting_dock && cursor_hits_dock && !dock_drag_active {
                            DOCK_VSYNC_ENTER_HINT.store(true, Ordering::Release);
                            runtime.wake_dock_surface();
                        }
                        if was_cursor_hitting_dock && !cursor_hits_dock && !dock_drag_active {
                            runtime.dock_handle.update_if(|state, _| {
                                if state.is_hovering() || state.hovered_index.is_some() {
                                    state.on_pointer_leave();
                                    true
                                } else {
                                    false
                                }
                            });
                            runtime.wake_dock_surface();
                        }
                        was_cursor_hitting_dock = cursor_hits_dock;

                        if decision.dock_peek_active
                            || at_bottom_2dip
                            || in_covered_dock_seam
                            || cursor_in_expanded_dock
                            || dock_hold_visible
                            || dock_popover_open
                        {
                            any_active_motion = true;
                        }
                    }
                }

                // 5. Independent per-monitor fullscreen isolation & top 2 DIP peek for all
                //    non-primary `MenuBar` instances.
                let sec_menubars = secondary_menubar_host
                    .try_lock()
                    .map(|h| h.snapshot_instances())
                    .unwrap_or_default();
                for (sec_rt, sec_comp) in &sec_menubars {
                    let sec_layout = sec_rt.current_layout();
                    let sec_mon = sec_layout.monitor_bounds_px();
                    let sec_scale = (sec_layout.scale as f32).max(0.5);
                    let sec_mode = cached_monitor_modes
                        .get(&sec_rt.hmonitor)
                        .copied()
                        .unwrap_or(MonitorWindowMode::NormalFloating);
                    let sec_fs = sec_mode.is_fullscreen();

                    if modes_refreshed {
                        let desired_mode = resolve_menubar_backdrop_mode(
                            cached_primary_mode,
                            sec_mode,
                            runtime.effective_reduce_transparency(),
                        );
                        if desired_mode != sec_rt.current_backdrop_mode() {
                            sec_rt.set_backdrop_mode(desired_mode);
                            sec_rt.app_handle.update_if(move |state, _| {
                                if state.backdrop_mode != desired_mode {
                                    state.backdrop_mode = desired_mode;
                                    true
                                } else {
                                    false
                                }
                            });
                            if let Ok(c) = sec_comp.lock() {
                                let _ = c.post_state_updated();
                            }
                            sec_rt.app_handle.wake();
                        }
                    }

                    let (fs_events, sec_has_delayed_show) = {
                        let mut fsm = sec_rt.fs_machine.lock().unwrap_or_else(|e| e.into_inner());
                        let evs = fsm.update_with_show_delay(now_ms, sec_fs, mb_fs_exit_delay_ms);
                        (evs, fsm.has_delayed_show() || fsm.is_transitioning())
                    };
                    if sec_has_delayed_show {
                        any_active_motion = true;
                    }
                    for ev in fs_events {
                        match ev {
                            FullscreenTransitionEvent::BeginHide => {
                                sec_rt.fullscreen_active.store(true, Ordering::Release);
                                sec_rt.fullscreen_peeking.store(false, Ordering::Release);
                                if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                                    pk.reset();
                                }
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |state, _| {
                                    state.set_fullscreen_hidden(true);
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.begin_fullscreen_hide();
                                    }
                                });
                            }
                            FullscreenTransitionEvent::FinishHide => {
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |_, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.finish_fullscreen_hide();
                                    }
                                });
                            }
                            FullscreenTransitionEvent::BeginShow => {
                                sec_rt.fullscreen_active.store(false, Ordering::Release);
                                sec_rt.fullscreen_peeking.store(false, Ordering::Release);
                                if let Ok(mut pk) = sec_rt.fs_peek.lock() {
                                    pk.reset();
                                }
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |state, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.begin_fullscreen_show();
                                    }
                                    state.set_fullscreen_hidden(false);
                                });
                            }
                            FullscreenTransitionEvent::FinishShow => {
                                let comp_ui = Arc::clone(sec_comp);
                                sec_rt.app_handle.update(move |_, _| {
                                    if let Ok(mut c) = comp_ui.lock() {
                                        c.finish_fullscreen_show();
                                    }
                                });
                            }
                        }
                    }

                    let sec_target_fs = sec_rt
                        .fs_machine
                        .lock()
                        .map(|m| m.target_fullscreen())
                        .unwrap_or(false);
                    if sec_fs || sec_target_fs {
                        let transitioning = sec_rt
                            .fs_machine
                            .lock()
                            .map(|m| m.is_transitioning())
                            .unwrap_or(false);
                        if sec_fs && !transitioning {
                            let at_top_2dip = cursor_opt.is_some_and(|pt| {
                                is_cursor_at_top_wake_edge(
                                    pt,
                                    sec_mon.left,
                                    sec_mon.right,
                                    sec_mon.top,
                                    sec_scale,
                                )
                            });
                            let prev_peek = sec_rt.fullscreen_peeking.load(Ordering::Acquire);
                            let in_mb = prev_peek
                                && cursor_opt.is_some_and(|(cx, cy)| {
                                    cx >= sec_mon.left
                                        && cx < sec_mon.right
                                        && cy >= sec_mon.top
                                        && cy <= sec_mon.top + sec_layout.menubar_height_px() + 4
                                });
                            let sec_popover_open = runtime.is_menubar_popover_open()
                                && runtime.active_focus_monitor() == sec_rt.hmonitor;
                            let peek_dec = sec_rt
                                .fs_peek
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .update(FullscreenOverlayPeekInput {
                                    now_ms,
                                    is_fullscreen: true,
                                    cursor_at_top_2dip: at_top_2dip,
                                    cursor_in_menubar: in_mb,
                                    menubar_popover_open: sec_popover_open,
                                    cursor_at_bottom_4dip: false,
                                    cursor_in_dock: false,
                                    dock_popover_open: false,
                                    dock_autohide_delay_ms: wake_dwell_ms,
                                });
                            if peek_dec.show_menubar_overlay != prev_peek {
                                let show = peek_dec.show_menubar_overlay;
                                sec_rt.fullscreen_peeking.store(show, Ordering::Release);
                                let comp_ui = Arc::clone(sec_comp);
                                let sec_hwnd = sec_rt.menubar_hwnd.load(Ordering::Acquire);
                                sec_rt.app_handle.update(move |state, _| {
                                    state.set_fullscreen_hidden(!show);
                                    if let Ok(mut c) = comp_ui.lock() {
                                        if show {
                                            c.begin_fullscreen_show();
                                            c.finish_fullscreen_show();
                                        } else {
                                            c.finish_fullscreen_hide();
                                        }
                                    }
                                    if show && sec_hwnd != 0 {
                                        let _ = ensure_menubar_overlay_topmost_interactive(sec_hwnd);
                                    }
                                });
                            }
                            if sec_rt.fullscreen_peeking.load(Ordering::Acquire) || at_top_2dip {
                                any_active_motion = true;
                            }
                        }
                    }
                }

                // 6. Window Fan hover-dwell (`400 ms`) & `150 ms` seam-crossing grace on the
                //    single global Dock (strictly non-activating & suppressed on drag/menu).
                let mut hovered_fan_target: Option<(WindowFanHoveredSlot, PopoverMonitorContext)> =
                    None;
                if let Some((cx, cy)) = cursor_opt {
                    let dock_hidden = runtime.dock_currently_hidden.load(Ordering::Acquire);
                    let dock_hwnd = runtime.dock_hwnd();
                    if !dock_hidden && dock_hwnd != 0 && !migration_ctrl.is_migrating() {
                        let (wx, wy) = dock_layout.dock_pos_px;
                        let (ww, wh) = (
                            dock_layout.dock_size_px.0 as i32,
                            dock_layout.dock_size_px.1 as i32,
                        );
                        if cx >= wx && cx < wx + ww && cy >= wy && cy < wy + wh {
                            let lx = (cx - wx) as f32 / dock_scale;
                            let ly = (cy - wy) as f32 / dock_scale;
                            if let Some(DockSlotHit::App {
                                entry,
                                anchor_x_dip,
                                ..
                            }) = runtime.hit_test_dock_slot_dip(lx, ly)
                                && !is_virtual_apps_launcher_id(&entry.app_id)
                            {
                                hovered_fan_target = Some((
                                    WindowFanHoveredSlot {
                                        monitor_hmonitor: runtime.active_dock_monitor(),
                                        app_id: entry.app_id,
                                        window_count: entry.windows.len(),
                                        anchor_x_dip,
                                    },
                                    PopoverMonitorContext::active_dock(&runtime),
                                ));
                            }
                        }
                    }
                }
                let (non_fan_open, fan_card_rect) = popovers
                    .try_lock()
                    .map(|p| {
                        (
                            p.is_non_fan_popover_open(),
                            p.is_window_fan_open()
                                .then(|| p.active_card_rect_px())
                                .flatten(),
                        )
                    })
                    .unwrap_or((false, None));
                let cursor_in_fan_card = fan_card_rect
                    .is_some_and(|r| cursor_opt.is_some_and(|(cx, cy)| r.contains(cx, cy)));
                let fan_dwell_ms =
                    u64::from(motion_cfg.tunables.dock_window_fan_dwell_ms);
                let fan_mon_ctx = hovered_fan_target.as_ref().map(|(_, ctx)| *ctx);
                let fan_slot = hovered_fan_target.map(|(slot, _)| slot);
                let fan_hover_active = fan_slot.as_ref().is_some_and(|s| s.window_count >= 2)
                    || cursor_in_fan_card
                    || fan_card_rect.is_some();
                let fan_action = runtime.tick_window_fan(WindowFanTickInput {
                    now_ms,
                    dwell_ms: fan_dwell_ms,
                    hovered_slot: fan_slot,
                    cursor_in_fan_card,
                    suppressed_by_ui: dock_drag_active || non_fan_open || is_escape_key_down(),
                });
                match fan_action {
                    WindowFanAction::Open {
                        monitor_hmonitor,
                        app_id,
                        anchor_x_dip,
                    } => {
                        if let Some(mon_ctx) = fan_mon_ctx {
                            runtime.mark_window_fan_opened(monitor_hmonitor, app_id.clone());
                            let rt_ui = Arc::clone(&runtime);
                            let pop_ui = Arc::clone(&popovers);
                            runtime.menubar_handle.update(move |_, _| {
                                if !open_window_fan_on_monitor(
                                    &app_id,
                                    anchor_x_dip,
                                    mon_ctx,
                                    &rt_ui,
                                    &pop_ui,
                                ) {
                                    rt_ui.dismiss_window_fan_visit();
                                }
                            });
                            runtime.wake_menubar_surface();
                        }
                    }
                    WindowFanAction::Close => {
                        let rt_ui = Arc::clone(&runtime);
                        let pop_ui = Arc::clone(&popovers);
                        runtime.menubar_handle.update(move |_, _| {
                            if let Ok(mut ctrl) = pop_ui.lock() {
                                ctrl.close_window_fan_only(&rt_ui);
                            }
                        });
                        runtime.wake_menubar_surface();
                    }
                    WindowFanAction::None => {}
                }

                let cursor_moved = cursor_opt != last_cursor;
                last_cursor = cursor_opt;
                let sleep_ms = if cursor_moved
                    || dirty
                    || topmost_coalescer.has_pending()
                    || any_active_motion
                    || dock_drag_active
                    || dock_hold_visible
                    || fan_hover_active
                    || pending_mm_reconcile
                    || cached_primary_fs
                    || cached_dock_fs
                {
                    CURSOR_ACTIVE_TICK_MS
                } else {
                    CURSOR_IDLE_TICK_MS
                };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        })
        .expect("spawn shell-app-fullscreen-autohide")
}

fn main() {
    let dpi_v2_ok = shell_win32::dpi::enable_process_per_monitor_dpi_v2();
    startup_metrics::mark_process_start();

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if should_attach_parent_console(&raw_args) {
        attach_parent_console_on_demand();
    }

    // Bound D3D12 suballocator blocks to 4 MiB so the shared GPU device does not reserve
    // multiple ~26 MiB write-combine slabs at idle.
    rune::set_gpu_memory_policy(GpuMemoryPolicy::Manual {
        block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
    });

    let cli = ShellCliArgs::parse(raw_args);
    if cli.show_help {
        print_help();
        return;
    }
    if cli.show_version {
        println!("shell-app {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // Read-only System Tray diagnostic: print every raw ToolbarWindow32 button and exit BEFORE any
    // COM / GPU / ExplorerGuard / AppBar initialization so the taskbar and work area stay untouched.
    if cli.list_tray {
        std::process::exit(tray_diag::run_list_tray_diagnostic());
    }

    let env_startup_metrics = std::env::var("RUNE_SHELL_STARTUP_METRICS")
        .ok()
        .is_some_and(|v| {
            let trimmed = v.trim();
            !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false")
        });
    startup_metrics::enable_stdout_metrics(cli.startup_metrics || env_startup_metrics);

    // Lock the main UI thread into OLE STA before GPU/DX12 drivers or WinRT Composition can
    // implicitly initialize COM as MTA (`COINIT_MULTITHREADED`) and break Dock `RegisterDragDrop`.
    let _ole_main_guard = match OleThreadGuard::init() {
        Ok(guard) => Some(guard),
        Err(err) => {
            eprintln!("[shell-app] OleThreadGuard::init failed: {err}");
            None
        }
    };
    struct MainThreadTlsCleanupGuard;
    impl Drop for MainThreadTlsCleanupGuard {
        fn drop(&mut self) {
            DOCK_VSYNC_HWND.store(0, Ordering::Release);
            DOCK_VSYNC_ENTER_HINT.store(false, Ordering::Release);
            register_tracked_dock_hwnd(0);
            let _ = DOCK_VSYNC_HANDLES.try_with(|cell| {
                *cell.borrow_mut() = None;
            });
            release_thread_backdrop_state();
            release_thread_tray_uia();
            release_thread_audio_endpoint();
        }
    }
    let _main_tls_guard = MainThreadTlsCleanupGuard;

    let spotlight_hotkey = match cli.parsed_launcher_hotkey() {
        Ok(spec) => spec,
        Err(err) => {
            eprintln!(
                "[shell-app] warning: invalid --launcher-hotkey '{}' ({err}); falling back to Alt+Space",
                cli.launcher_hotkey
            );
            HotkeySpec::default_spotlight()
        }
    };
    let hotkey_label = spotlight_hotkey.label.clone();

    let is_headless = cli.is_headless();
    let is_virtual_desktop = cli.is_virtual_desktop();
    let targeted_window = cli.targeted_window().map(str::to_string);
    let requested_size_dip = cli.requested_size_dip();
    let benchmark_startup_ms = cli.benchmark_startup_ms;

    if !is_headless {
        // Begin warming the single shared DX12 GPU device + pipelines on a background thread
        // immediately after `set_gpu_memory_policy` and `OleThreadGuard::init`, running in
        // parallel with settings/pin loads, `ExplorerGuard::engage`, and `EventLoop::build`.
        rune::warm_gpu_default();
        rune::fast_exit(emergency_restore_all);
        init_shell_logger_with_level(
            true,
            cli.debug_log
                || cli.startup_metrics
                || benchmark_startup_ms.is_some()
                || cfg!(debug_assertions),
        );
        if benchmark_startup_ms.is_none() && signal_previous_shell_instance() {
            log_info("signaled previous shell-app instance to exit cleanly");
            thread::sleep(Duration::from_millis(450));
        }
        log_info(format!(
            "shell-app starting dpi_v2_ok={dpi_v2_ok} pid={}",
            std::process::id()
        ));
    }

    // Load persistent user settings (`%APPDATA%\rune-mac-shell\settings.json`; defaults: system
    // `zh`/`en` + `dock_auto_hide = true`). Apply & persist CLI `--lang` when provided.
    let mut settings_store = ShellSettingsStore::load_or_default();
    let cli_locale = match cli.parsed_locale() {
        Ok(loc) => loc,
        Err(err) => {
            eprintln!("[shell-app] warning: {err}; using saved/system language");
            None
        }
    };
    let initial_locale = match cli_locale {
        Some(loc) => {
            if !is_headless && let Err(err) = settings_store.set_language(loc.code()) {
                eprintln!("[shell-app] ShellSettingsStore::set_language failed: {err}");
            }
            loc
        }
        None => UiLocale::from_code(&settings_store.settings().language).unwrap_or_else(|| {
            if detect_system_locale_is_zh() {
                UiLocale::ZhCn
            } else {
                UiLocale::EnUs
            }
        }),
    };
    let initial_dock_auto_hide = if is_headless {
        false
    } else {
        settings_store.settings().dock_auto_hide
    };

    // Safety Guard #1: ALWAYS install panic + Ctrl+C/close/logoff/shutdown restoration hooks and
    // capture the original primary monitor `SPI_GETWORKAREA` BEFORE touching Explorer or AppBars.
    // Atomic Handoff (Req 2): engage `ExplorerGuard` with `defer_taskbar_hide: true` so the
    // native Windows taskbar stays visible until Dock Frame 0 finishes `surface.present()`!
    ExplorerGuard::install_panic_and_ctrlc_hooks();
    if cli.should_register_appbar() {
        let _ = capture_original_workarea_once();
    }

    let _explorer_guard: Option<Arc<ExplorerGuard>> = if cli.should_engage_explorer_guard() {
        match ExplorerGuard::engage(ExplorerGuardOptions {
            hide_taskbar: !cli.keep_taskbar,
            hide_desktop_icons: cli.hide_desktop_icons,
            defer_taskbar_hide: true,
        }) {
            Ok(guard) => Some(Arc::new(guard)),
            Err(err) => {
                eprintln!("[shell-app] ExplorerGuard::engage failed: {err}");
                None
            }
        }
    } else {
        None
    };
    let explorer_guard_for_frame0 = _explorer_guard.as_ref().map(Arc::downgrade);
    let want_hide_taskbar = cli.should_engage_explorer_guard() && !cli.keep_taskbar;

    let dock_compositor = Arc::new(Mutex::new(DockCompositorState::new()));
    let menubar_compositor = Arc::new(Mutex::new(MenuBarCompositorState::new()));
    let popover_controller = Arc::new(Mutex::new(PopoverController::new(
        hotkey_label,
        !is_headless,
    )));
    let spotlight_controller = Arc::new(Mutex::new(SpotlightController::new(!is_headless)));
    let apps_launcher_controller = Arc::new(Mutex::new(AppsLauncherController::new(!is_headless)));
    let secondary_menubar_host = Arc::new(Mutex::new(SecondaryMenuBarHost::default()));
    let live_services = Arc::new(Mutex::new(LiveServices::empty()));
    let frame0_gate = Arc::new(PostFrame0Gate::new());
    let bootstrap_stop = Arc::new(AtomicBool::new(false));
    let bootstrap_thread: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let enforce_menubar_workarea = cli.should_register_appbar();

    let dock_comp_for_factory = Arc::clone(&dock_compositor);
    let menu_comp_for_factory = Arc::clone(&menubar_compositor);
    let pop_for_factory = Arc::clone(&popover_controller);
    let sp_for_factory = Arc::clone(&spotlight_controller);
    let apps_for_factory = Arc::clone(&apps_launcher_controller);
    let sec_for_factory = Arc::clone(&secondary_menubar_host);
    let services_for_factory = Arc::clone(&live_services);
    let frame0_gate_for_factory = Arc::clone(&frame0_gate);
    let bootstrap_stop_for_factory = Arc::clone(&bootstrap_stop);
    let bootstrap_thread_for_factory = Arc::clone(&bootstrap_thread);

    let run_result = rune::try_run_windows_with_args(
        RunOptions::default(),
        cli.rune_args,
        move |displays| {
            let base_layout = select_primary_display(displays);
            let icon_store = if is_headless {
                Arc::new(UiIconStore::default())
            } else {
                Arc::new(UiIconStore::with_async_loader(Arc::new(
                    AsyncDockIconLoader::start_default(),
                )))
            };
            let mut pin_store = PinStore::load_or_seed();
            let initial_settings = settings_store.settings().clone().normalized();
            if !is_headless {
                let _ = sync_apps_launcher_pin(
                    &mut pin_store,
                    initial_settings.show_apps_launcher,
                    initial_locale,
                );
            }
            let initial_recent_store = if is_headless {
                RecentAppStore::load_or_empty_at(std::env::temp_dir().join(format!(
                    "rune_shell_headless_init_recents_{}.json",
                    std::process::id()
                )))
            } else {
                RecentAppStore::load_or_empty()
            };
            let initial_override_store = if is_headless {
                IconOverrideStore::load_or_empty_at(std::env::temp_dir().join(format!(
                    "rune_shell_headless_init_overrides_{}.json",
                    std::process::id()
                )))
            } else {
                IconOverrideStore::load_or_empty()
            };

            let (initial_entries, initial_recent_ids) = if is_headless {
                build_initial_dock_entries_with_recents(
                    &pin_store,
                    &initial_recent_store,
                    initial_settings.show_recents,
                )
            } else {
                build_fast_initial_dock_entries_with_recents(
                    &pin_store,
                    &initial_recent_store,
                    initial_settings.show_recents,
                )
            };
            let initial_pinned_count = initial_entries.iter().filter(|e| e.is_pinned).count();
            let initial_dock_cfg = DockLayoutConfig {
                base_icon_dip: initial_settings.dock_icon_size_dip as f32,
                max_scale: initial_settings.dock_magnify_percent as f32 / 100.0,
                pinned_count: initial_pinned_count,
                trailing_utility_count: if initial_settings.downloads_stack { 2 } else { 1 },
            };
            let layout = if is_headless {
                base_layout.with_dock_scale_metrics_for_layout(
                    initial_entries.len(),
                    initial_dock_cfg,
                )
            } else {
                base_layout.with_dock_layout_config(initial_entries.len(), initial_dock_cfg)
            };
            let initial_items = if initial_entries.is_empty() && is_headless {
                build_fallback_demo_items()
            } else {
                icon_store.build_dock_items_with_options(
                    &initial_entries,
                    initial_settings.icon_tiles,
                    Some(&initial_override_store),
                )
            };
            let initial_downloads_path =
                resolve_downloads_folder(initial_settings.downloads_folder.as_deref());
            let initial_downloads_stack = icon_store.build_downloads_stack_view(
                initial_settings.downloads_stack,
                initial_downloads_path.as_deref(),
                initial_locale,
            );

            let initial_dock_size_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip.unwrap_or(layout.dock_size_dip)
            } else {
                layout.dock_size_dip
            };

            // Dynamic Dock squircle bounds mirror (live `HostBackdrop` commits post-Present in
            // `.on_frame_drawn`, while `InteractiveHitRegions` updates lockstep on every frame).
            let dock_comp_for_bounds = Arc::clone(&dock_comp_for_factory);
            let on_bounds_changed = Arc::new(move |bounds: DockBoundsDip| {
                let _stage = enter_ui_stage(UiStage::BoundsSync);
                if let Ok(mut comp) = dock_comp_for_bounds.lock() {
                    comp.record_bounds_from_callback(bounds);
                }
            });
            let dock_comp_for_anim = Arc::clone(&dock_comp_for_factory);
            let on_animation_active = Arc::new(move |active: bool| {
                if let Ok(comp) = dock_comp_for_anim.lock() {
                    comp.set_anim_timer_active(active);
                }
            });

            let initial_dock_callbacks = DockCallbacks {
                on_bounds_changed: Some(on_bounds_changed),
                on_animation_active: Some(on_animation_active),
                ..Default::default()
            };
            let initial_monitor_width_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip
                    .map(|(w, _)| w)
                    .unwrap_or(layout.monitor_width_dip())
            } else {
                publish_live_dock_monitor_width_dip(layout.monitor_width_dip());
                layout.monitor_width_dip()
            };
            let mut initial_dock_state =
                DockState::new(initial_items, initial_dock_callbacks, initial_dock_size_dip);
            initial_dock_state.set_external_cursor_sampling(!is_headless);
            initial_dock_state.set_monitor_width_dip(initial_monitor_width_dip);
            initial_dock_state.set_base_icon_size_dip(initial_dock_cfg.base_icon_dip);
            initial_dock_state.set_max_scale(initial_dock_cfg.max_scale);
            initial_dock_state.set_recent_app_ids(initial_recent_ids);
            initial_dock_state.set_locale(initial_locale);
            initial_dock_state.set_downloads_stack(initial_downloads_stack);
            let initial_recycle_status = if is_headless {
                shell_win32::query_recycle_bin()
            } else {
                initial_recycle_bin_status()
            };
            let initial_recycle =
                icon_store.build_recycle_bin_view(initial_recycle_status, initial_locale);
            initial_dock_state.set_recycle_bin(initial_recycle);

            let dock_spec = AppSpec {
                scenes: &[("hover", dock_scene_hover)],
                poll: Some(shell_dock_poll),
                ..AppSpec::new(
                    "Rune Dock",
                    initial_dock_size_dip,
                    DockState::default,
                    shell_dock_view,
                )
            };
            let dock_comp_for_frame = Arc::clone(&dock_comp_for_factory);
            let frame0_gate_for_dock = Arc::clone(&frame0_gate_for_factory);
            let dock_app = App::new(dock_spec)
                .frame_latency(1)
                .init(move || initial_dock_state)
                .on_frame_drawn(move |rt| {
                    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
                    let presented_rt = rt.state.reduce_transparency;
                    let presented_bounds = rt.state.current_animated_bounds();
                    let presented_hit_rect = rt.state.current_pill_hit_rect();
                    if let Ok(mut guard) = dock_comp_for_frame.lock() {
                        guard.sync_presented_frame(
                            presented_bounds,
                            presented_hit_rect,
                            presented_rt,
                        );
                    }
                    if startup_metrics::global().on_dock_frame_presented()
                        == startup_metrics::StartupHandoffAction::TriggerDeferredHideAndBootstrap
                    {
                        sync_wgpu_ready_metric();
                        if !is_headless {
                            let mut hid_native = false;
                            if want_hide_taskbar
                                && let Some(eg) =
                                    explorer_guard_for_frame0.as_ref().and_then(Weak::upgrade)
                            {
                                hid_native = eg.hide_taskbars_now();
                            }
                            startup_metrics::global().record_native_tray_hidden(!hid_native);
                            frame0_gate_for_dock.notify_ready();
                            if let Some(snap) =
                                startup_metrics::global().take_ready_summary_once()
                            {
                                startup_metrics::emit_metrics_line(&snap);
                            }
                        } else {
                            startup_metrics::global().record_native_tray_hidden(true);
                        }
                    }
                })
                .on_window_geometry(|state, geom, _| {
                    let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                        geom.scale_factor as f32
                    } else {
                        1.0
                    };
                    let width_dip = (geom.physical_size.0 as f32) / scale;
                    let height_dip = (geom.physical_size.1 as f32) / scale;
                    let prev_scale = current_dock_vsync_dpi();
                    publish_dock_vsync_dpi(scale);
                    let prev_size = state.window_size;
                    state.set_pixel_scale(scale);
                    let live_mw =
                        f32::from_bits(DOCK_LIVE_MONITOR_WIDTH_DIP_BITS.load(Ordering::Acquire));
                    if live_mw.is_finite() && live_mw > 0.0 {
                        state.set_monitor_width_dip(live_mw);
                    } else if width_dip.is_finite() && width_dip > 0.0 {
                        state.set_monitor_width_dip(width_dip);
                    }
                    state.set_window_size(width_dip, height_dip);
                    (prev_scale - scale).abs() > 1e-3
                        || (prev_size.0 - width_dip).abs() > 0.25
                        || (prev_size.1 - height_dip).abs() > 0.25
                });
            let dock_handle = dock_app.handle();

            // MenuBar window state + spec (fixed 28 DIP height — never resized for dropdowns!).
            *DOCK_COMPOSITOR_SLOT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&dock_comp_for_factory));
            let menu_comp_for_geom = Arc::clone(&menu_comp_for_factory);
            *MENUBAR_COMPOSITOR_SLOT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(menu_comp_for_geom);

            // In headless `--snap` mode (`TrayTracker` is disabled), seed real Win11
            // `NotifyIconSettings` icons directly for crisp snapshots. In live mode, `TrayTracker`
            // runs asynchronously after Dock Frame 0 so startup never blocks on COM/UIA/WIC.
            let seeded_tray = if is_headless {
                enumerate_notify_icon_settings()
            } else {
                Vec::new()
            };
            let initial_menubar_width_dip = if is_headless && !is_virtual_desktop {
                requested_size_dip
                    .map(|(w, _)| w)
                    .unwrap_or(layout.menubar_size_dip.0)
            } else {
                layout.menubar_size_dip.0
            };
            let mut initial_menubar_state = if is_headless {
                build_initial_menubar_state(
                    MenuBarCallbacks::default(),
                    initial_locale,
                    &icon_store,
                    &seeded_tray,
                )
            } else {
                build_fast_initial_menubar_state(
                    MenuBarCallbacks::default(),
                    initial_locale,
                    &icon_store,
                    &seeded_tray,
                )
            };
            initial_menubar_state.window_width_dip = initial_menubar_width_dip;
            let menubar_spec = AppSpec {
                scenes: &[
                    ("battery-full-charging", menubar_scene_battery_full_charging),
                    ("battery-80-on-battery", menubar_scene_battery_80_on_battery),
                ],
                poll: Some(menubar_poll),
                ..AppSpec::new(
                    "Rune MenuBar",
                    (initial_menubar_width_dip, MENUBAR_HEIGHT_DIP),
                    MenuBarState::default,
                    menubar_view,
                )
            };
            let menubar_app = App::new(menubar_spec)
                .frame_latency(1)
                .init(move || initial_menubar_state)
                .on_window_geometry(|state, geom, _| {
                    let scale = if geom.scale_factor.is_finite() && geom.scale_factor > 0.0 {
                        geom.scale_factor as f32
                    } else {
                        1.0
                    };
                    let width_dip = (geom.physical_size.0 as f32) / scale;
                    let height_dip = (geom.physical_size.1 as f32) / scale;
                    let width_changed = (state.window_width_dip - width_dip).abs() > 0.5;
                    state.window_width_dip = width_dip;
                    let comp = MENUBAR_COMPOSITOR_SLOT.get().and_then(|slot| {
                        slot.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .cloned()
                    });
                    if let Some(comp) = comp
                        && let Ok(mut guard) = comp.lock()
                    {
                        guard.apply_geometry(width_dip, height_dip, scale);
                    }
                    width_changed
                })
                .on_frame_drawn(|rt| {
                    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
                    let presented_mode = rt.state.backdrop_mode;
                    let presented_rt = rt.state.reduce_transparency;
                    let comp = MENUBAR_COMPOSITOR_SLOT.get().and_then(|slot| {
                        slot.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .cloned()
                    });
                    if let Some(comp) = comp
                        && let Ok(mut guard) = comp.lock()
                    {
                        guard.sync_presented_backdrop_mode(presented_mode, presented_rt);
                    }
                    if startup_metrics::global().record_menubar_first_frame() {
                        sync_wgpu_ready_metric();
                        if let Some(snap) = startup_metrics::global().take_ready_summary_once() {
                            startup_metrics::emit_metrics_line(&snap);
                        }
                    }
                });
            let menubar_handle = menubar_app.handle();

            // Popover window (lazily created & GPU-released on close in live mode, WS_EX_NOACTIVATE).
            let popover_spec = AppSpec {
                scenes: &[
                    ("cc-main", popover_scene_cc_main),
                    ("cc-wired", popover_scene_cc_wired),
                    ("cc-wifi", popover_scene_cc_wifi),
                    ("cc-bluetooth", popover_scene_cc_bluetooth),
                    ("menubar-network-wifi", popover_scene_menubar_network_wifi),
                    ("menubar-network-wired", popover_scene_menubar_network_wired),
                ],
                poll: Some(popover_poll),
                ..AppSpec::new(
                    "Rune Popover",
                    (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
                    PopoverState::default,
                    popover_view,
                )
            };
            let mut popover_app = App::new(popover_spec).frame_latency(1).init(move || {
                let mut st = PopoverState::new(PopoverContent::default(), PopoverCallbacks::default());
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let popover_handle = popover_app.handle();

            // Spotlight window (lazily created & GPU-released on close in live mode, focusable).
            let spotlight_spec = AppSpec::new(
                "Rune Spotlight",
                (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
                SpotlightState::default,
                spotlight_view,
            );
            let mut spotlight_app = App::new(spotlight_spec).frame_latency(1).init(move || {
                let mut st = SpotlightState::new(SpotlightCallbacks::default());
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let spotlight_handle = spotlight_app.handle();

            // Dock Apps Launcher window (lazily created & GPU-released on close in live mode, focusable).
            let apps_launcher_spec = AppSpec::new(
                "Rune Apps Launcher",
                (APPS_LAUNCHER_WIDTH_DIP, APPS_LAUNCHER_HEIGHT_DIP),
                AppsLauncherState::default,
                apps_launcher_view,
            );
            let mut apps_launcher_app =
                App::new(apps_launcher_spec).frame_latency(1).init(move || {
                    let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
                    st.set_locale(initial_locale);
                    if !is_headless {
                        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                    }
                    st
                });
            let apps_launcher_handle = apps_launcher_app.handle();

            // Tahoe Mini Volume HUD window (lazily created, WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).
            let volume_hud_spec = AppSpec {
                poll: Some(popover_poll),
                ..AppSpec::new(
                    "Rune Volume HUD",
                    (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                    PopoverState::default,
                    popover_view,
                )
            };
            let mut volume_hud_app = App::new(volume_hud_spec).frame_latency(1).init(move || {
                let mut st = PopoverState::new(
                    PopoverContent::VolumeHud {
                        level: 0,
                        muted: false,
                        locale: initial_locale,
                    },
                    PopoverCallbacks::default(),
                );
                st.set_locale(initial_locale);
                if !is_headless {
                    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
                }
                st
            });
            let volume_hud_handle = volume_hud_app.handle();
            let volume_hud_init = VolumeHudController::new(
                volume_hud_handle.clone(),
                !is_headless,
            );
            let volume_hud_visible = volume_hud_init.visible_flag();
            let volume_hud_controller = Arc::new(Mutex::new(volume_hud_init));
            if let Ok(mut pop) = pop_for_factory.lock() {
                pop.set_volume_hud(Arc::downgrade(&volume_hud_controller));
            }

            // Create deferred SpotlightIndexer only outside headless mode: scanning `%ProgramData%`
            // Start Menu `.lnk` shortcuts starts `>= 350ms` AFTER Dock Frame 0 presents!
            let spotlight_indexer = if !is_headless {
                let idx = SpotlightIndexer::new_deferred();
                idx.set_locale_is_zh(initial_locale == UiLocale::ZhCn);
                Some(idx)
            } else {
                None
            };

            let runtime = Arc::new(ShellRuntime::new(
                layout,
                is_headless,
                Arc::clone(&icon_store),
                menubar_handle.clone(),
                dock_handle.clone(),
                popover_handle.clone(),
                spotlight_handle.clone(),
                initial_entries,
                pin_store,
                settings_store,
                initial_locale,
                initial_dock_auto_hide,
                spotlight_indexer,
            ));
            runtime.set_enforce_menubar_workarea(enforce_menubar_workarea);
            runtime.set_hide_native_taskbars(want_hide_taskbar);
            {
                let init_cfg = runtime.current_motion_config();
                let init_rm = runtime.effective_reduce_motion();
                let init_rt = runtime.effective_reduce_transparency();
                let cfg_d = init_cfg.clone();
                dock_handle.update(move |st, _| {
                    st.set_motion_config(cfg_d);
                    st.set_reduce_motion(init_rm);
                    st.set_reduce_transparency(init_rt);
                });
                let cfg_m = init_cfg.clone();
                menubar_handle.update(move |st, _| {
                    st.motion_config = cfg_m;
                    st.reduce_motion = init_rm;
                    st.set_reduce_transparency(init_rt);
                });
                let cfg_p = init_cfg.clone();
                popover_handle.update(move |st, _| {
                    st.set_motion_config(cfg_p);
                    st.set_reduce_motion(init_rm);
                    st.set_reduce_transparency(init_rt);
                });
                spotlight_handle.update(move |st, _| {
                    st.set_motion_config(init_cfg);
                    st.set_reduce_motion(init_rm);
                    st.set_reduce_transparency(init_rt);
                });
            }
            if let Ok(mut comp) = dock_comp_for_factory.lock() {
                comp.bind_runtime(&runtime);
            }
            record_ui_heartbeat();
            {
                let mut tray_guard = runtime
                    .tray_entries
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *tray_guard = seeded_tray;
            }
            {
                let dock_comp_sync_weak = Arc::downgrade(&dock_comp_for_factory);
                runtime.set_dock_autohide_sync(Arc::new(move |hidden| {
                    if let Some(comp_arc) = dock_comp_sync_weak.upgrade()
                        && let Ok(mut comp) = comp_arc.lock()
                    {
                        comp.set_auto_hidden(hidden);
                    }
                }));
                let dock_comp_reconf_weak = Arc::downgrade(&dock_comp_for_factory);
                let rt_reconf_weak = Arc::downgrade(&runtime);
                runtime.set_dock_layout_reconfigure(Arc::new(move |next_layout| {
                    if let Some(rt_live) = rt_reconf_weak.upgrade() {
                        let dc_opt = dock_comp_reconf_weak.upgrade();
                        enqueue_dock_reposition(
                            PendingDockReposition {
                                layout: next_layout,
                                preserve_zorder: false,
                                post_action: None,
                            },
                            dc_opt.as_ref(),
                            &rt_live,
                        );
                    }
                }));
                let dock_comp_weak = Arc::downgrade(&dock_comp_for_factory);
                runtime.set_dock_wake(Arc::new(move || {
                    if let Some(comp_arc) = dock_comp_weak.upgrade()
                        && let Ok(dc) = comp_arc.lock()
                    {
                        let _ = dc.post_state_updated();
                    }
                }));
                let menu_comp_weak = Arc::downgrade(&menu_comp_for_factory);
                let primary_mb_wake_handle = runtime.menubar_handle.clone();
                runtime.set_menubar_wake(Arc::new(move || {
                    if let Some(comp_arc) = menu_comp_weak.upgrade()
                        && let Ok(mc) = comp_arc.lock()
                    {
                        let _ = mc.post_state_updated();
                    }
                    primary_mb_wake_handle.wake();
                }));
            }

            let tray_hover_session: Arc<Mutex<TrayHoverSessionState>> =
                Arc::new(Mutex::new(TrayHoverSessionState::default()));

            // Wire live callbacks into all Rune window states once handles exist.
            {
                runtime.set_apps_launcher_handle(apps_launcher_handle.clone());
                let rt_apps_toggle = Arc::downgrade(&runtime);
                let apps_toggle_ctrl = Arc::clone(&apps_for_factory);
                let pop_apps_toggle = Arc::clone(&pop_for_factory);
                let sp_apps_toggle = Arc::clone(&sp_for_factory);
                runtime.set_apps_launcher_toggle(Arc::new(move |mon_opt| {
                    let Some(rt_live) = rt_apps_toggle.upgrade() else {
                        return;
                    };
                    let rt_ui = Arc::clone(&rt_live);
                    let apps_ui = Arc::clone(&apps_toggle_ctrl);
                    let pop_ui = Arc::clone(&pop_apps_toggle);
                    let sp_ui = Arc::clone(&sp_apps_toggle);
                    rt_live.menubar_handle.update(move |_, _| {
                        let spotlight_open = sp_ui.lock().is_ok_and(|sp| sp.is_open());
                        if spotlight_open {
                            SpotlightController::close_arc(&sp_ui, &rt_ui);
                        }
                        if let Ok(mut ctrl) = apps_ui.lock() {
                            ctrl.toggle(mon_opt, &rt_ui, &pop_ui);
                        }
                    });
                    rt_live.wake_menubar_surface();
                }));

                // 1. Popover callbacks (including Window Fan card selection)
                let pop_cbs = build_popover_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                );
                let rt_fan_sel = Arc::clone(&runtime);
                let pop_fan_sel = Arc::clone(&pop_for_factory);
                let on_window_fan_select = Arc::new(move |hwnd: isize, is_minimized: bool| {
                    if let Ok(mut ctrl) = pop_fan_sel.lock() {
                        ctrl.close(&rt_fan_sel);
                    }
                    handle_window_fan_select_action(hwnd, is_minimized, &rt_fan_sel);
                });
                popover_handle.update(move |state, _| {
                    state.callbacks = pop_cbs;
                    state.set_on_window_fan_select(Some(on_window_fan_select));
                });

                // 2. Spotlight callbacks
                let sp_cbs = build_spotlight_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                );
                spotlight_handle.update(move |state, _| {
                    state.callbacks = sp_cbs;
                });

                // 2b. Apps Launcher callbacks
                let apps_cbs = build_apps_launcher_callbacks(
                    Arc::clone(&runtime),
                    Arc::clone(&apps_for_factory),
                );
                apps_launcher_handle.update(move |state, _| {
                    state.callbacks = apps_cbs;
                });

                // 3. Dock callbacks (macOS Dock click FSM + modifier matrix + launch bounce + right-click)
                let rt_click = Arc::clone(&runtime);
                let pop_for_dock_click = Arc::clone(&pop_for_factory);
                let dock_comp_for_click = Arc::clone(&dock_comp_for_factory);
                let on_click_app = Arc::new(move |app_id: &str| {
                    execute_dock_app_click(
                        app_id,
                        None,
                        &rt_click,
                        &pop_for_dock_click,
                        &rt_click.dock_handle,
                        &|| {
                            if let Ok(dc) = dock_comp_for_click.lock() {
                                let _ = dc.post_state_updated();
                            }
                        },
                    );
                });

                let rt_rclick = Arc::clone(&runtime);
                let pop_rclick = Arc::clone(&pop_for_factory);
                let on_secondary_click_app = Arc::new(move |app_id: &str, anchor_x_dip: f32| {
                    rt_rclick.clear_dock_press_snapshot();
                    open_dock_app_context_menu(app_id, anchor_x_dip, &rt_rclick, &pop_rclick);
                });

                let rt_trash_weak = Arc::downgrade(&runtime);
                let pop_trash_weak = Arc::downgrade(&pop_for_factory);
                runtime.set_recycle_bin_change(Arc::new(move || {
                    let (Some(rt_live), Some(pop_live)) =
                        (rt_trash_weak.upgrade(), pop_trash_weak.upgrade())
                    else {
                        return;
                    };
                    if !rt_live.dock_popover_open.load(Ordering::Acquire) {
                        return;
                    }
                    let rt_ui = Arc::clone(&rt_live);
                    rt_live.menubar_handle.update(move |_, _| {
                        if let Ok(mut ctrl) = pop_live.lock() {
                            ctrl.refresh_recycle_bin_if_open(&rt_ui, &pop_live);
                        }
                    });
                    rt_live.wake_menubar_surface();
                }));

                let rt_trash = Arc::clone(&runtime);
                let pop_trash = Arc::clone(&pop_for_factory);
                let on_recycle_bin_click =
                    Arc::new(move |is_right_click: bool, anchor_x_dip: f32| {
                        if is_right_click {
                            open_recycle_bin_context_menu(anchor_x_dip, &rt_trash, &pop_trash);
                        } else {
                            if rt_trash.take_dock_long_press_consumed()
                                || rt_trash.is_dock_drag_active()
                                || rt_trash.take_dock_drag_click_suppressed()
                            {
                                rt_trash.dock_handle.update(|state, _| {
                                    let _ = state.take_suppressed_click();
                                });
                                return;
                            }
                            if let Ok(mut ctrl) = pop_trash.lock() {
                                ctrl.close(&rt_trash);
                            }
                            thread::spawn(|| {
                                if let Err(err) = open_recycle_bin() {
                                    eprintln!("[shell-app] open_recycle_bin failed: {err}");
                                }
                            });
                        }
                    });

                let rt_reorder = Arc::clone(&runtime);
                let on_reorder_pin: DockPinReorderCallback =
                    Arc::new(move |from_idx: usize, to_idx: usize, app_id: &str| {
                        rt_reorder.reorder_pinned_dock_app(from_idx, to_idx, app_id);
                    });

                let rt_unpin = Arc::clone(&runtime);
                let on_unpin_drag_out: DockPinUnpinCallback = Arc::new(move |app_id: &str| {
                    rt_unpin.unpin_dock_app_from_drag(app_id);
                });

                let rt_drag_cap = Arc::clone(&runtime);
                let pop_drag_cap = Arc::clone(&pop_for_factory);
                let on_drag_capture_changed: DockDragCaptureCallback =
                    Arc::new(move |active: bool| {
                        rt_drag_cap.set_dock_drag_active(active);
                        if active {
                            rt_drag_cap.dismiss_window_fan_visit();
                        }
                        if active
                            && rt_drag_cap.is_dock_popover_open()
                            && let Ok(mut ctrl) = pop_drag_cap.try_lock()
                        {
                            ctrl.close(&rt_drag_cap);
                        }
                        if let Some(handle) = rt_drag_cap.dock_drag_capture_handle() {
                            if active {
                                handle.cancel_long_press();
                                if let Err(err) = handle.set_pointer_drag_capture(true) {
                                    eprintln!(
                                        "[shell-app] Dock set_pointer_drag_capture(true) failed: {err}"
                                    );
                                    rt_drag_cap.set_dock_drag_active(false);
                                    rt_drag_cap.set_dock_drag_click_suppressed(false);
                                    rt_drag_cap.dock_handle.update(|state, _| {
                                        state.cancel_drag();
                                    });
                                    rt_drag_cap.wake_dock_surface();
                                }
                            } else {
                                let _ = handle.set_pointer_drag_capture(false);
                            }
                        }
                    });

                let rt_dl_click = Arc::clone(&runtime);
                let pop_dl_click = Arc::clone(&pop_for_factory);
                let on_downloads_stack_click: DownloadsStackClickCallback =
                    Arc::new(move |is_right_click: bool, anchor_x_dip: f32| {
                        if is_right_click {
                            open_downloads_stack_context_menu(
                                anchor_x_dip,
                                &rt_dl_click,
                                &pop_dl_click,
                            );
                        } else {
                            if rt_dl_click.take_dock_long_press_consumed()
                                || rt_dl_click.is_dock_drag_active()
                                || rt_dl_click.take_dock_drag_click_suppressed()
                            {
                                rt_dl_click.dock_handle.update(|state, _| {
                                    let _ = state.take_suppressed_click();
                                });
                                return;
                            }
                            open_downloads_stack_popover(
                                anchor_x_dip,
                                &rt_dl_click,
                                &pop_dl_click,
                            );
                        }
                    });

                let rt_blank_rclick = Arc::clone(&runtime);
                let pop_blank_rclick = Arc::clone(&pop_for_factory);
                *DOCK_BLANK_RCLICK_SLOT
                    .get_or_init(|| Mutex::new(None))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    Some(Arc::new(move |anchor_x_dip: f32| {
                        open_dock_settings_menu(anchor_x_dip, &rt_blank_rclick, &pop_blank_rclick);
                    }));

                if !is_headless {
                    let rt_rec = Arc::clone(&runtime);
                    let pop_rec = Arc::clone(&pop_for_factory);
                    let sp_rec = Arc::clone(&sp_for_factory);
                    let hud_rec = Arc::clone(&volume_hud_controller);
                    let hover_rec = Arc::clone(&tray_hover_session);
                    let sec_rec = Arc::clone(&sec_for_factory);
                    *MULTI_MONITOR_RECONCILE_SLOT
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(move || {
                        if rt_rec.take_due_multi_monitor_reconcile(monotonic_now_ms())
                            && let Ok(mut host) = sec_rec.lock()
                        {
                            host.reconcile_on_ui_thread(
                                &rt_rec,
                                &pop_rec,
                                &sp_rec,
                                &hud_rec,
                                &hover_rec,
                            );
                        }
                    }));
                }

                let rt_init_snap = Arc::clone(&runtime);
                dock_handle.update(move |state, _| {
                    state.callbacks.on_click_app = Some(on_click_app);
                    state.callbacks.on_secondary_click_app = Some(on_secondary_click_app);
                    state.callbacks.on_downloads_stack_click = Some(on_downloads_stack_click);
                    state.callbacks.on_recycle_bin_click = Some(on_recycle_bin_click);
                    state.callbacks.on_reorder_pin = Some(on_reorder_pin);
                    state.callbacks.on_unpin_drag_out = Some(on_unpin_drag_out);
                    state.callbacks.on_drag_capture_changed = Some(on_drag_capture_changed);
                    rt_init_snap.sync_dock_live_hit_snapshot(state);
                });

                if !is_headless {
                    let icon_store_drain = Arc::clone(&icon_store);
                    *DOCK_ICON_DRAIN_SLOT
                        .get_or_init(|| Mutex::new(None))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some(Arc::new(move || icon_store_drain.drain_async_dock_icons()));

                    let dock_handle_wake = dock_handle.clone();
                    let rt_icon_wake = Arc::downgrade(&runtime);
                    icon_store.set_async_loader_wake(Arc::new(move || {
                        dock_handle_wake.wake();
                        if let Some(rt) = rt_icon_wake.upgrade() {
                            rt.wake_dock_surface();
                        }
                    }));
                }

                // 4. Primary MenuBar callbacks (shared factory with independent secondary MenuBars)
                let mb_comp_ctx = Arc::clone(&menu_comp_for_factory);
                let rt_ctx = Arc::clone(&runtime);
                let primary_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync> =
                    Arc::new(move || {
                        mb_comp_ctx
                            .lock()
                            .map(|c| c.current_monitor_context(&rt_ctx))
                            .unwrap_or_else(|_| PopoverMonitorContext::primary(&rt_ctx))
                    });
                let mb_comp_drag_cap = Arc::downgrade(&menu_comp_for_factory);
                let primary_drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync> =
                    Arc::new(move |active| {
                        if let Some(c_arc) = mb_comp_drag_cap.upgrade()
                            && let Ok(c) = c_arc.lock()
                        {
                            if active {
                                c.begin_drag_capture();
                            } else {
                                c.end_drag_capture();
                            }
                        }
                    });
                let primary_mb_callbacks = build_live_menubar_callbacks(
                    true,
                    primary_ctx_provider,
                    primary_drag_capture_cb,
                    Arc::clone(&tray_hover_session),
                    Arc::clone(&runtime),
                    Arc::clone(&pop_for_factory),
                    Arc::clone(&sp_for_factory),
                    Arc::clone(&volume_hud_controller),
                );
                let init_tray_expanded = !is_headless && runtime.tray_is_expanded();
                let init_tray_explicit = !is_headless;
                menubar_handle.update(move |state, _| {
                    state.callbacks = primary_mb_callbacks;
                    if init_tray_explicit {
                        state.tray_zones_explicit = true;
                        state.tray_expanded = init_tray_expanded;
                    }
                });
            }

            // Start ALL live background Win32 services asynchronously strictly AFTER Dock Frame 0
            // finishes `surface.present()` + `ExplorerGuard::hide_taskbars_now()` so zero Win32 /
            // COM / UIA / AppBar / RecycleBin / Spotlight work ever delays Frame 0.
            if !is_headless {
                {
                    let mut svc = services_for_factory
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    svc.runtime = Some(Arc::clone(&runtime));
                }

                let gate_boot = Arc::clone(&frame0_gate_for_factory);
                let stop_boot = Arc::clone(&bootstrap_stop_for_factory);
                runtime.set_workarea_stop_flag(Arc::clone(&stop_boot));
                let services_weak = Arc::downgrade(&services_for_factory);
                let rt_boot = Arc::clone(&runtime);
                let menu_comp_boot = Arc::clone(&menu_comp_for_factory);
                let dock_comp_boot = Arc::clone(&dock_comp_for_factory);
                let pop_boot = Arc::clone(&pop_for_factory);
                let sp_boot = Arc::clone(&sp_for_factory);
                let apps_boot = Arc::clone(&apps_for_factory);
                let sec_boot = Arc::clone(&sec_for_factory);
                let hud_boot = Arc::clone(&volume_hud_controller);
                let hud_vis_boot = Arc::clone(&volume_hud_visible);

                let boot_handle = thread::Builder::new()
                    .name("shell-app-post-frame0-bootstrap".into())
                    .spawn(move || {
                        if !gate_boot.wait_ready_or_stop(&stop_boot) {
                            return;
                        }
                        let _com = ComGuard::init_mta();

                        let Some(services_arc) = services_weak.upgrade() else {
                            return;
                        };
                        let svc_stop_flag = {
                            let mut svc = services_arc
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            match ShellWatchdog::start() {
                                Ok(wd) => svc._watchdog = Some(wd),
                                Err(err) => {
                                    eprintln!("[shell-app] ShellWatchdog::start failed: {err}");
                                }
                            }
                            Arc::clone(&svc.stop_flag)
                        };

                        // 0. Clean replacement handoff listener (`Local\RuneMacShellReplaceEvent`)
                        if benchmark_startup_ms.is_none() && !stop_boot.load(Ordering::Acquire) {
                            let rt_replace = Arc::clone(&rt_boot);
                            match InstanceReplaceListener::start(move || {
                                log_info("received replace signal; exiting gracefully");
                                rt_replace.quit_shell();
                            }) {
                                Ok(listener) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._replace_listener = Some(listener);
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[shell-app] InstanceReplaceListener::start failed: {err}"
                                    );
                                }
                            }
                        }

                        // 1. Multi-Hotkey Listener: Ctrl+Alt+Shift+Q (Escape) + Alt+Space (Spotlight)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_escape = Arc::clone(&rt_boot);
                            let rt_sp_hk = Arc::clone(&rt_boot);
                            let pop_sp_hk = Arc::clone(&pop_boot);
                            let sp_hk = Arc::clone(&sp_boot);
                            match GlobalHotkeyListener::start(
                                Some(spotlight_hotkey),
                                move || {
                                    rt_escape.quit_shell();
                                },
                                move || {
                                    let rt_ui = Arc::clone(&rt_sp_hk);
                                    let pop_ui = Arc::clone(&pop_sp_hk);
                                    let sp_ui = Arc::clone(&sp_hk);
                                    rt_sp_hk.spotlight_handle.update(move |state, _| {
                                        let _ = SpotlightController::trigger_with_state(
                                            &sp_ui,
                                            None,
                                            state,
                                            &rt_ui,
                                            &pop_ui,
                                        );
                                    });
                                },
                            ) {
                                Ok(listener) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._hotkey = Some(listener);
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[shell-app] GlobalHotkeyListener::start failed: {err}"
                                    );
                                }
                            }
                        }

                        // 1b. Same-app window cycling (`Alt + ~` / `Alt + Shift + ~`)
                        if !stop_boot.load(Ordering::Acquire) {
                            let cycle_specs = vec![
                                CompositorHotkeySpec::alt_tilde(WINDOW_CYCLE_HOTKEY_ID)
                                    .with_norepeat(true),
                                CompositorHotkeySpec::new(
                                    WINDOW_CYCLE_HOTKEY_ID + 1,
                                    HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT | HOTKEY_MOD_NOREPEAT,
                                    VK_OEM_3_U32,
                                    "Alt+Shift+~",
                                ),
                            ];
                            match GlobalHotkeyGuard::start(
                                cycle_specs,
                                Arc::new(move |id| {
                                    let reverse = id != WINDOW_CYCLE_HOTKEY_ID;
                                    thread::spawn(move || {
                                        if let Err(err) = cycle_foreground_app_windows(reverse) {
                                            eprintln!(
                                                "[shell-app] cycle_foreground_app_windows failed: {err}"
                                            );
                                        }
                                    });
                                }),
                            ) {
                                Ok(guard) => {
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._window_cycle_hotkey = Some(guard);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] GlobalHotkeyGuard(Alt+~) failed: {err}");
                                }
                            }
                        }

                        // 1c. Low-priority asynchronous `SHQueryRecycleBinW` (updates Dock Trash silently)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_rb = Arc::clone(&rt_boot);
                            query_recycle_bin_async(move |status| {
                                rt_rb.apply_recycle_bin_status(status);
                            });
                        }

                        // 1d. Strict one-shot per-topology WorkArea initialization
                        //     (`setup_monitor_workareas_once`) AFTER Dock Frame 0 + taskbar hide:
                        //     per-monitor `ABM_NEW` + `ABM_QUERYPOS` (forced `abd.rc = bar_rect`) +
                        //     `ABM_SETPOS` + `120 ms` one-shot `SPI_SETWORKAREA(flags = 0)` interior
                        //     seam fallback + one-shot pre-existing `IsZoomed` alignment.
                        rt_boot.mark_post_frame0_handoff_done();
                        if !stop_boot.load(Ordering::Acquire) && enforce_menubar_workarea {
                            for _ in 0..20 {
                                if rt_boot.complete_workarea_topology_snapshot().is_some()
                                    || !gate_boot.sleep_or_stop(&stop_boot, Duration::from_millis(10))
                                {
                                    break;
                                }
                            }
                            rt_boot.request_workarea_setup_for_topology_if_changed(Some(
                                Arc::clone(&stop_boot),
                            ));
                        }

                        // 1e. Background wallpaper luminance contrast sampling (off Frame-0 path)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_wp_init = Arc::clone(&rt_boot);
                            crate::os_services::thread_pool::submit_mta(move || {
                                let _ = rt_wp_init.sample_wallpaper_dot_contrast();
                            });
                        }

                        // 2. Live SHELLHOOK + WinEvent window tracker -> updates Dock, MenuBar, & foreground target
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_tracker = Arc::clone(&rt_boot);
                            let rt_geo = Arc::clone(&rt_boot);
                            let rt_shell = Arc::clone(&rt_boot);
                            let rt_flash = Arc::clone(&rt_boot);
                            let dock_comp_for_tracker = Arc::clone(&dock_comp_boot);
                            let last_pre_captured_fg_hwnd =
                                std::sync::atomic::AtomicIsize::new(0);
                            let last_total_tracked_hwnds =
                                std::sync::atomic::AtomicUsize::new(0);
                            let last_tracked_hwnd_fingerprint =
                                std::sync::atomic::AtomicU64::new(0);
                            match WindowTracker::start_with_all_callbacks_and_flash(
                                move |snap: &DockSnapshot| {
                                    rt_tracker.mark_window_event_dirty();
                                    let _ = prune_dead_app_hidden_hwnds();
                                    let total_hwnds: usize =
                                        snap.apps.iter().map(|a| a.windows.len()).sum();
                                    let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
                                    for app in &snap.apps {
                                        for w in &app.windows {
                                            fp ^= w.hwnd as u64;
                                            fp = fp.wrapping_mul(0x0100_0000_01b3);
                                        }
                                    }
                                    let prev_hwnds = last_total_tracked_hwnds
                                        .swap(total_hwnds, Ordering::AcqRel);
                                    let prev_fp = last_tracked_hwnd_fingerprint
                                        .swap(fp, Ordering::AcqRel);
                                    if total_hwnds != prev_hwnds || fp != prev_fp {
                                        rt_tracker.request_tray_refresh();
                                    }
                                    if (total_hwnds < prev_hwnds || fp != prev_fp)
                                        && let Some(client) = rt_tracker.genie_client()
                                    {
                                        client.prune_dead_windows();
                                    }
                                    rt_tracker.update_from_snapshot(snap);
                                    let stop_bounce_app_ids =
                                        rt_tracker.reconcile_dock_snapshot_app_ids(snap);
                                    let (mut annotated_apps, recent_ids) =
                                        rt_tracker.process_tracker_apps_with_recents(&snap.apps);
                                    rt_tracker.annotate_dock_unread_counts(
                                        &mut annotated_apps,
                                        snap.foreground.hwnd,
                                    );
                                    let active_app_id = annotated_apps
                                        .iter()
                                        .find(|a| a.is_active)
                                        .map(|a| a.app_id.clone());
                                    let next_app_count = annotated_apps.len();
                                    {
                                        let mut guard = rt_tracker
                                            .dock_entries
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        *guard = annotated_apps.clone();
                                    }

                                    let dock_cfg =
                                        rt_tracker.current_dock_layout_config(&annotated_apps);
                                    let cur_layout = rt_tracker.current_dock_layout();
                                    let active_hmon = rt_tracker.active_dock_monitor();
                                    let resized_layout = cur_layout
                                        .resize_dock_for_layout_if_needed(next_app_count, dock_cfg);
                                    if let Some(next_layout) = resized_layout {
                                        publish_live_dock_monitor_width_dip(
                                            next_layout.monitor_width_dip(),
                                        );
                                        rt_tracker
                                            .update_active_dock_layout(active_hmon, next_layout);
                                    } else {
                                        let next_metrics_layout = cur_layout
                                            .with_dock_scale_metrics_for_layout(
                                                next_app_count,
                                                dock_cfg,
                                            );
                                        if next_metrics_layout.dock_scale_metrics
                                            != cur_layout.dock_scale_metrics
                                            || next_metrics_layout.dock_layout_config
                                                != cur_layout.dock_layout_config
                                        {
                                            rt_tracker.update_active_dock_layout(
                                                active_hmon,
                                                next_metrics_layout,
                                            );
                                        }
                                    }
                                    let ui_items =
                                        rt_tracker.build_dock_items_for_entries(&annotated_apps);
                                    rt_tracker.store_pending_dock_items(
                                        resized_layout,
                                        ui_items,
                                        recent_ids,
                                    );
                                    if !stop_bounce_app_ids.is_empty()
                                        || active_app_id.is_some()
                                        || rt_tracker
                                            .dock_ui_pending
                                            .compare_exchange(
                                                false,
                                                true,
                                                Ordering::AcqRel,
                                                Ordering::Acquire,
                                            )
                                            .is_ok()
                                    {
                                        let rt_ui = Arc::clone(&rt_tracker);
                                        let dc_resize = Arc::clone(&dock_comp_for_tracker);
                                        rt_tracker.dock_handle.update(move |state, _| {
                                            let _tick_probe =
                                                startup_metrics::MainThreadTickProbe::enter();
                                            let _stage = enter_ui_stage(UiStage::DockSync);
                                            rt_ui.dock_ui_pending.store(false, Ordering::Release);
                                            if let Some((
                                                pending_layout,
                                                pending_items,
                                                pending_recent_ids,
                                            )) = rt_ui.take_pending_dock_items()
                                            {
                                                if let Some(next_layout) = pending_layout {
                                                    state.set_monitor_width_dip(
                                                        next_layout.monitor_width_dip(),
                                                    );
                                                    state.set_window_size(
                                                        next_layout.dock_size_dip.0,
                                                        next_layout.dock_size_dip.1,
                                                    );
                                                    enqueue_dock_reposition(
                                                        PendingDockReposition {
                                                            layout: next_layout,
                                                            preserve_zorder: false,
                                                            post_action: None,
                                                        },
                                                        Some(&dc_resize),
                                                        &rt_ui,
                                                    );
                                                }
                                                state.set_recent_app_ids(pending_recent_ids);
                                                state.set_items(pending_items);
                                                rt_ui.sync_dock_live_hit_snapshot(state);
                                            }
                                            for app_id in stop_bounce_app_ids {
                                                if let Some(live_idx) =
                                                    state.find_live_app_index(&app_id)
                                                {
                                                    state.stop_bounce(live_idx);
                                                }
                                            }
                                            if let Some(ref fg_id) = active_app_id {
                                                state.finish_bounce_after_current_hop_for_app(
                                                    fg_id,
                                                );
                                            }
                                        });
                                    }
                                    if let Ok(dc) = dock_comp_for_tracker.lock() {
                                        let _ = dc.post_state_updated();
                                    }

                                    let is_own_fg = rt_tracker.is_own_hwnd(snap.foreground.hwnd);
                                    let manageable_fg =
                                        rt_tracker.active_foreground_target_hwnd().is_some();
                                    if let Some((app_name, window_title)) =
                                        ShellRuntime::resolve_menubar_foreground_labels(
                                            &snap.foreground,
                                            is_own_fg,
                                            manageable_fg,
                                        )
                                    {
                                        if !app_name.is_empty()
                                            && snap.foreground.hwnd != 0
                                            && !rt_tracker.are_window_animations_disabled()
                                            && last_pre_captured_fg_hwnd
                                                .swap(snap.foreground.hwnd, Ordering::AcqRel)
                                                != snap.foreground.hwnd
                                            && let Some(client) = rt_tracker.genie_client()
                                        {
                                            client.pre_capture(snap.foreground.hwnd);
                                        }
                                        rt_tracker.broadcast_to_all_menubars_if(move |state| {
                                            if state.active_app_name == app_name
                                                && state.active_window_title == window_title
                                            {
                                                false
                                            } else {
                                                state.active_app_name = app_name.clone();
                                                state.active_window_title = window_title.clone();
                                                true
                                            }
                                        });
                                        rt_tracker.wake_all_menubar_surfaces();
                                    }
                                },
                                move || {
                                    rt_geo.mark_window_event_dirty();
                                    let moved_hwnd = take_pending_genie_recapture_hwnd();
                                    if moved_hwnd != 0
                                        && !rt_geo.are_window_animations_disabled()
                                        && let Some(fg) = rt_geo.active_foreground_target_hwnd()
                                        && moved_hwnd == fg
                                        && let Some(client) = rt_geo.genie_client()
                                    {
                                        client.pre_capture_moved(fg);
                                    }
                                },
                                move || {
                                    rt_shell.refresh_recycle_bin();
                                },
                                move |ev: &WindowFlashEvent| {
                                    let _ = rt_flash.handle_window_flash_event(ev);
                                },
                            ) {
                                Ok(tracker) => {
                                    let tracker_arc = Arc::new(tracker);
                                    let tracker_weak = Arc::downgrade(&tracker_arc);
                                    rt_boot.set_tracker_refresh(Arc::new(move |reload_pinned| {
                                        if let Some(trk) = tracker_weak.upgrade() {
                                            trk.refresh_now(reload_pinned);
                                        }
                                    }));
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._window_tracker = Some(tracker_arc);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] WindowTracker::start failed: {err}");
                                }
                            }
                        }

                        // 3. Live System Tray tracker (`120 ms` incremental `TrayScanner` +
                        //    `Shell_TrayWnd` proxy + `NotifyIconSettings` + WIC PNG)
                        if !stop_boot.load(Ordering::Acquire) {
                            let rt_tray_trk = Arc::clone(&rt_boot);
                            let tray_proxy_mode = rt_boot.tray_proxy_mode();
                            match TrayTracker::start_with_mode(
                                move |items| {
                                    let _ = rt_tray_trk.dispatch_live_tray_snapshot_with_hook(
                                        items,
                                        || {
                                            (
                                                startup_metrics::MainThreadTickProbe::enter(),
                                                enter_ui_stage(UiStage::TraySync),
                                            )
                                        },
                                    );
                                },
                                tray_proxy_mode,
                            ) {
                                Ok(tracker) => {
                                    rt_boot
                                        .attach_tray_tracker_rects(tracker.screen_rects_handle());
                                    let tray_arc = Arc::new(tracker);
                                    let tray_weak = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_refresh(Arc::new(move || {
                                        if let Some(trk) = tray_weak.upgrade() {
                                            trk.check_liveness_now();
                                        }
                                    }));
                                    let tray_weak_layout = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_local_layout_sync(Arc::new(move |ordered| {
                                        if let Some(trk) = tray_weak_layout.upgrade() {
                                            trk.apply_local_layout_sync(ordered);
                                        }
                                    }));
                                    let tray_weak_click = Arc::downgrade(&tray_arc);
                                    rt_boot.set_tray_click_notify(Arc::new(
                                        move |runtime_id, tray_id| {
                                            if let Some(trk) = tray_weak_click.upgrade() {
                                                if runtime_id.0 != 0 {
                                                    trk.notify_slot_clicked(runtime_id);
                                                } else {
                                                    trk.clear_blinking_by_id(tray_id);
                                                }
                                            }
                                        },
                                    ));
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._tray_tracker = Some(tray_arc);
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] TrayTracker::start failed: {err}");
                                }
                            }
                        }

                        // 4. Event-driven OsServicesHub (0 Hz idle polling for CoreAudio, Power,
                        //    Network, Bluetooth/Wi-Fi Radios, GSMTC Media, Personalize, UWP apps)
                        //    + lightweight local clock & on-demand Control Center telemetry ticker.
                        if !stop_boot.load(Ordering::Acquire) {
                            let hub = start_os_services_hub(
                                Arc::clone(&rt_boot),
                                Arc::clone(&hud_boot),
                                Arc::clone(&pop_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc._os_services_hub = Some(hub);
                            } else {
                                rt_boot.set_os_services_hub(None);
                                drop(hub);
                            }
                        }

                        if !stop_boot.load(Ordering::Acquire) {
                            let handle = spawn_status_and_media_poller(
                                Arc::clone(&svc_stop_flag),
                                Arc::clone(&rt_boot),
                                Arc::clone(&pop_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc.status_thread = Some(handle);
                            } else {
                                svc_stop_flag.store(true, Ordering::Release);
                                rt_boot.notify_status_worker();
                                let _ = handle.join();
                            }
                        }

                        // 5. Fullscreen suspension + cross-monitor Dock migration + Smart Auto-Hide
                        if !stop_boot.load(Ordering::Acquire) {
                            let handle = spawn_autohide_and_fullscreen_poller(
                                Arc::clone(&svc_stop_flag),
                                Arc::clone(&rt_boot),
                                Arc::clone(&menu_comp_boot),
                                Arc::clone(&dock_comp_boot),
                                Arc::clone(&pop_boot),
                                Arc::clone(&sp_boot),
                                Arc::clone(&apps_boot),
                                Arc::clone(&sec_boot),
                                Arc::clone(&hud_boot),
                                Arc::clone(&hud_vis_boot),
                            );
                            if !stop_boot.load(Ordering::Acquire)
                                && let Ok(mut svc) = services_arc.lock()
                            {
                                svc.autohide_thread = Some(handle);
                            } else {
                                svc_stop_flag.store(true, Ordering::Release);
                                let _ = handle.join();
                            }
                        }

                        // 6. GPU VSync Genie minimize/restore overlay & dual minimize detector
                        if benchmark_startup_ms.is_none()
                            && !stop_boot.load(Ordering::Acquire)
                            && rt_boot.genie_enabled()
                        {
                            let anim_disabled_flag = rt_boot.window_animations_disabled_flag();
                            match GenieActorGuard::start_with_animations_disabled(
                                Arc::clone(&anim_disabled_flag),
                            ) {
                                Ok((guard, client)) => {
                                    rt_boot.set_genie_client(Some(client.clone()));
                                    if !rt_boot.are_window_animations_disabled()
                                        && let Ok(entries) = rt_boot.dock_entries.read()
                                    {
                                        let mut pre_count = 0usize;
                                        for entry in entries.iter() {
                                            for win in &entry.windows {
                                                if !win.is_minimized && win.hwnd != 0 {
                                                    client.pre_capture(win.hwnd);
                                                    pre_count += 1;
                                                    if pre_count >= 12 {
                                                        break;
                                                    }
                                                }
                                            }
                                            if pre_count >= 12 {
                                                break;
                                            }
                                        }
                                    }
                                    if !stop_boot.load(Ordering::Acquire)
                                        && let Ok(mut svc) = services_arc.lock()
                                    {
                                        svc._genie_actor = Some(guard);
                                    }
                                    let rt_genie = Arc::clone(&rt_boot);
                                    match GenieMinimizeHook::start_with_disabled_flag(
                                        Arc::clone(&anim_disabled_flag),
                                        move |trigger| {
                                            if rt_genie.are_window_animations_disabled() {
                                                return;
                                            }
                                            // An explicit Dock / menu Genie session already owns this window.
                                            if shell_win32::global_genie_registry().is_active(trigger.hwnd) {
                                                return;
                                            }
                                            let icon_rect = rt_genie
                                                .dock_slot_screen_rect_px(None, trigger.hwnd);
                                            let dock_hwnd = rt_genie.dock_hwnd();
                                            let duration_ms = rt_genie
                                                .current_motion_config()
                                                .measured
                                                .minimize_genie_ms;
                                            client.minimize_from_hook(
                                                trigger.hwnd,
                                                trigger.snapshot,
                                                icon_rect,
                                                dock_hwnd,
                                                duration_ms,
                                                false,
                                            );
                                        },
                                    ) {
                                        Ok(hook) => {
                                            if !stop_boot.load(Ordering::Acquire)
                                                && let Ok(mut svc) = services_arc.lock()
                                            {
                                                svc._genie_hook = Some(hook);
                                            }
                                        }
                                        Err(err) => {
                                            eprintln!(
                                                "[shell-app] GenieMinimizeHook::start failed: {err}"
                                            );
                                        }
                                    }
                                }
                                Err(err) => {
                                    eprintln!("[shell-app] GenieActorGuard::start failed: {err}");
                                }
                            }
                        }

                        // 7. Trigger deferred Spotlight Start Menu scan strictly >= 350ms after
                        //    Dock Frame 0 so disk traversal never contends with cold start.
                        if !stop_boot.load(Ordering::Acquire)
                            && let Some(ref idx) = rt_boot.spotlight_indexer
                        {
                            idx.trigger_scan_after(Duration::from_millis(
                                DEFAULT_SPOTLIGHT_SCAN_DELAY_MS,
                            ));
                        }

                        // 8. Optional `--benchmark-startup[=MS]`: let background services settle,
                        //    emit final metrics including `max_frame_stall_ms`, and exit cleanly.
                        if let Some(settle_ms) = benchmark_startup_ms
                            && gate_boot
                                .sleep_or_stop(&stop_boot, Duration::from_millis(settle_ms))
                        {
                            let final_snap = startup_metrics::global().snapshot();
                            startup_metrics::emit_metrics_line(&final_snap);
                            rt_boot.quit_shell();
                        }
                    })
                    .ok();

                if let Ok(mut slot) = bootstrap_thread_for_factory.lock() {
                    *slot = boot_handle;
                }
            }

            // In single-window headless mode with explicit `--size`, let Rune's CLI `--size`
            // drive physical surface dimensions; in live and `--desktop` modes use exact `layout`.
            let use_layout_px = !is_headless || is_virtual_desktop || requested_size_dip.is_none();
            let popover_initially_visible = targeted_window.as_deref() == Some("popover");
            let spotlight_initially_visible = targeted_window.as_deref() == Some("spotlight");
            let apps_launcher_initially_visible =
                targeted_window.as_deref() == Some("apps_launcher");

            // Build Rune WindowSpecs with raw Win32 HWND compositor attachment.
            let menu_comp_created = Arc::clone(&menu_comp_for_factory);
            let dock_comp_for_dpi = Arc::clone(&dock_comp_for_factory);
            let pop_for_dpi = Arc::clone(&pop_for_factory);
            let sp_for_dpi = Arc::clone(&sp_for_factory);
            let apps_for_dpi = Arc::clone(&apps_for_factory);
            let rt_menu_created = Arc::clone(&runtime);
            let pop_for_mb = Arc::clone(&pop_for_factory);
            let sp_for_mb = Arc::clone(&sp_for_factory);
            let hud_for_mb = Arc::clone(&volume_hud_controller);
            let hover_for_mb = Arc::clone(&tray_hover_session);
            let menubar_window = WindowSpec::from_app("menubar", menubar_app)
                .configured_options(shell_overlay_window_options(
                    layout.menubar_pos_px,
                    use_layout_px.then_some(layout.menubar_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if !is_headless
                        && let Some(hwnd) = extract_win32_hwnd(&handle)
                    {
                        rt_menu_created.set_menubar_hwnd(hwnd);
                        let topo = rt_menu_created
                            .refresh_monitor_topology(enumerate_all_monitor_metrics());
                        let primary_hmon = rt_menu_created.primary_monitor_id();
                        let _ = install_menubar_appbar_subclass(hwnd, primary_hmon);
                        let (app_count, cur_cfg) = {
                            let guard = rt_menu_created
                                .dock_entries
                                .read()
                                .unwrap_or_else(|e| e.into_inner());
                            (
                                guard.len(),
                                rt_menu_created.current_dock_layout_config(&guard),
                            )
                        };
                        let metrics = topo
                            .primary()
                            .map(|d| d.metrics)
                            .unwrap_or_else(|| query_monitor_metrics_for_hwnd(hwnd));
                        let live_layout = compute_shell_layout_from_metrics(metrics)
                            .with_dock_layout_config(app_count, cur_cfg);
                        publish_live_dock_monitor_width_dip(live_layout.monitor_width_dip());
                        rt_menu_created.update_layout(live_layout);
                        let is_active_dock = primary_hmon == 0
                            || rt_menu_created.active_dock_monitor() == primary_hmon;
                        if is_active_dock {
                            rt_menu_created.update_active_dock_layout(primary_hmon, live_layout);
                        }
                        let mw = live_layout.monitor_width_dip();
                        let (dw, dh) = live_layout.dock_size_dip;
                        let scale_f32 = live_layout.scale as f32;
                        let rt_dock_sync = Arc::clone(&rt_menu_created);
                        rt_menu_created.dock_handle.update(move |ds, _| {
                            if is_active_dock {
                                ds.set_pixel_scale(scale_f32);
                                ds.set_monitor_width_dip(mw);
                                ds.set_window_size(dw, dh);
                                rt_dock_sync.sync_dock_live_hit_snapshot(ds);
                            }
                        });
                        rt_menu_created.menubar_handle.update(move |mb, _| {
                            mb.monitor_id = primary_hmon;
                        });
                        if primary_hmon != 0 {
                            rt_menu_created.set_active_focus_monitor(primary_hmon);
                        }
                        // Note: `enforce_all_monitors_menubar_workarea` is intentionally deferred
                        // to the post-Dock-Frame-0 background bootstrapper so `menubar.on_created`
                        // never stalls Dock creation or fights a still-visible native taskbar.
                        rt_menu_created.schedule_multi_monitor_reconcile_immediate();
                        log_info(format!(
                            "menubar created hwnd=0x{hwnd:x} dpi={} scale={} monitor_phys={:?} bar_px={:?} dock_px={:?}",
                            metrics.dpi,
                            metrics.scale,
                            metrics.size_phys,
                            live_layout.menubar_size_px,
                            live_layout.dock_size_px
                        ));

                        let rt_disp = Arc::downgrade(&rt_menu_created);
                        let mc_disp = Arc::downgrade(&menu_comp_created);
                        let dc_disp = Arc::downgrade(&dock_comp_for_dpi);
                        let pop_disp = Arc::downgrade(&pop_for_dpi);
                        let sp_disp = Arc::downgrade(&sp_for_dpi);
                        let apps_disp = Arc::downgrade(&apps_for_dpi);
                        let on_display_change = Arc::new(move |kind: DisplayChangeKind| {
                            if kind == DisplayChangeKind::SettingChangeWorkArea {
                                return;
                            }
                            let (
                                Some(rt_ui),
                                Some(mc_ui),
                                Some(dc_ui),
                                Some(pop_ui),
                                Some(sp_ui),
                                Some(apps_ui),
                            ) = (
                                rt_disp.upgrade(),
                                mc_disp.upgrade(),
                                dc_disp.upgrade(),
                                pop_disp.upgrade(),
                                sp_disp.upgrade(),
                                apps_disp.upgrade(),
                            ) else {
                                return;
                            };
                            rt_ui.mark_display_dirty();
                            rt_ui.schedule_multi_monitor_reconcile();
                            let rt_bar = Arc::clone(&rt_ui);
                            let reason = format!("wm:{kind:?}");
                            rt_bar.menubar_handle.update(move |mb_state, _| {
                                let _stage = enter_ui_stage(UiStage::DisplayChange);
                                apply_live_display_layout(
                                    mb_state,
                                    hwnd,
                                    &rt_ui,
                                    &mc_ui,
                                    &dc_ui,
                                    &pop_ui,
                                    &sp_ui,
                                    &apps_ui,
                                    &reason,
                                );
                            });
                        });

                        // Apply styles & initial pixel positioning BEFORE acquiring `menu_comp_created`.
                        prepare_menubar_hwnd_unlocked(hwnd, live_layout);
                        if let Ok(mut comp) = menu_comp_created.lock() {
                            comp.attach_hwnd(
                                &handle,
                                hwnd,
                                primary_hmon,
                                live_layout,
                                rt_menu_created.menubar_handle.clone(),
                                on_display_change,
                                &hover_for_mb,
                                &rt_menu_created,
                                &pop_for_mb,
                                &sp_for_mb,
                                &hud_for_mb,
                            );
                        }
                    }
                })
                .boxed();

            let dock_comp_created = Arc::clone(&dock_comp_for_factory);
            let rt_dock_created = Arc::clone(&runtime);
            let pop_dock_created = Arc::clone(&pop_for_factory);
            let dock_window = WindowSpec::from_app("dock", dock_app)
                .configured_options(shell_overlay_window_options(
                    layout.dock_pos_px,
                    use_layout_px.then_some(layout.dock_size_px),
                    true,
                    true,
                ))
                .on_created(move |handle| {
                    if !is_headless
                        && let Some(hwnd) = extract_win32_hwnd(&handle)
                    {
                        rt_dock_created.set_dock_hwnd(hwnd);
                        let live_layout = rt_dock_created.current_dock_layout();
                        let mw = live_layout.monitor_width_dip();
                        let (dw, dh) = live_layout.dock_size_dip;
                        let scale_f32 = live_layout.scale as f32;
                        let rt_dock_sync = Arc::clone(&rt_dock_created);
                        rt_dock_created.dock_handle.update(move |ds, _| {
                            ds.set_pixel_scale(scale_f32);
                            ds.set_monitor_width_dip(mw);
                            ds.set_window_size(dw, dh);
                            rt_dock_sync.sync_dock_live_hit_snapshot(ds);
                        });
                        log_info(format!(
                            "dock created hwnd=0x{hwnd:x} pos={:?} size_px={:?}",
                            live_layout.dock_pos_px, live_layout.dock_size_px
                        ));
                        // Apply overlay styles & atomic initial bounds BEFORE acquiring `dock_comp_created`.
                        prepare_dock_hwnd_unlocked(hwnd, live_layout);
                        if let Ok(mut comp) = dock_comp_created.lock() {
                            comp.attach_hwnd(&handle, hwnd, live_layout, &pop_dock_created);
                        }
                        rt_dock_created.schedule_multi_monitor_reconcile_immediate();
                    }
                })
                .boxed();

            if !is_headless {
                let pop_created = Arc::clone(&pop_for_factory);
                let rt_pop_created = Arc::clone(&runtime);
                let pop_released = Arc::clone(&pop_for_factory);
                let rt_pop_released = Arc::clone(&runtime);
                popover_app = popover_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = pop_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_pop_created, &pop_created);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = pop_released.lock() {
                            ctrl.on_hwnd_released(&rt_pop_released);
                        }
                    });

                let sp_created = Arc::clone(&sp_for_factory);
                let rt_sp_created = Arc::clone(&runtime);
                let sp_released = Arc::clone(&sp_for_factory);
                let rt_sp_released = Arc::clone(&runtime);
                spotlight_app = spotlight_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle) {
                            SpotlightController::attach_hwnd_arc(
                                &sp_created,
                                handle,
                                hwnd,
                                &rt_sp_created,
                            );
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = sp_released.lock() {
                            ctrl.on_hwnd_released(&rt_sp_released);
                        }
                    });

                let apps_created = Arc::clone(&apps_for_factory);
                let rt_apps_created = Arc::clone(&runtime);
                let apps_released = Arc::clone(&apps_for_factory);
                let rt_apps_released = Arc::clone(&runtime);
                apps_launcher_app = apps_launcher_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = apps_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_apps_created, &apps_created);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = apps_released.lock() {
                            ctrl.on_hwnd_released(&rt_apps_released);
                        }
                    });

                let hud_created = Arc::clone(&volume_hud_controller);
                let rt_hud_created = Arc::clone(&runtime);
                let hud_released = Arc::clone(&volume_hud_controller);
                let rt_hud_released = Arc::clone(&runtime);
                volume_hud_app = volume_hud_app
                    .windowless()
                    .release_gpu_when_closed()
                    .on_window(move |handle| {
                        if let Some(hwnd) = extract_win32_hwnd(handle)
                            && let Ok(mut ctrl) = hud_created.lock()
                        {
                            ctrl.attach_hwnd(handle, hwnd, &rt_hud_created);
                        }
                    })
                    .on_window_released(move |_handle| {
                        if let Ok(mut ctrl) = hud_released.lock() {
                            ctrl.on_hwnd_released(&rt_hud_released);
                        }
                    });
            }

            let popover_window = WindowSpec::from_app("popover", popover_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    (is_headless && use_layout_px).then_some(layout.initial_popover_size_px()),
                    true, // WS_EX_NOACTIVATE: never steals focus from foreground apps
                    popover_initially_visible,
                ))
                .boxed();

            let spotlight_window = WindowSpec::from_app("spotlight", spotlight_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    (is_headless && use_layout_px).then_some(layout.initial_spotlight_size_px()),
                    false, // Focusable: Spotlight accepts immediate keyboard input!
                    spotlight_initially_visible,
                ))
                .boxed();

            let apps_launcher_window = WindowSpec::from_app("apps_launcher", apps_launcher_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    None,
                    false, // Focusable: Apps Launcher accepts search & arrow-key input
                    apps_launcher_initially_visible,
                ))
                .boxed();

            let volume_hud_window = WindowSpec::from_app("volume_hud", volume_hud_app)
                .configured_options(shell_overlay_window_options(
                    layout.monitor_origin,
                    None,
                    true, // WS_EX_NOACTIVATE: Tahoe Volume HUD never steals keyboard focus
                    false,
                ))
                .boxed();

            vec![
                menubar_window,
                dock_window,
                popover_window,
                spotlight_window,
                apps_launcher_window,
                volume_hud_window,
            ]
        },
    );

    // Stop and join the post-Frame-0 bootstrapper BEFORE tearing down LiveServices & ExplorerGuard.
    bootstrap_stop.store(true, Ordering::Release);
    frame0_gate.notify_ready();
    if let Ok(mut slot) = bootstrap_thread.lock()
        && let Some(handle) = slot.take()
    {
        let _ = handle.join();
    }

    // Tear down live threads, hooks, and Win32 compositor bindings BEFORE releasing ExplorerGuard & AppBar.
    set_tray_hover_winevent_watch(0, 0, None);
    if let Some(slot) = MENUBAR_COMPOSITOR_SLOT.get() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    *DOCK_COMPOSITOR_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_REPOSITION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *PENDING_DOCK_DPI_SYNC
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_BLANK_RCLICK_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *MULTI_MONITOR_RECONCILE_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *DOCK_ICON_DRAIN_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    let teardown_rt = live_services
        .lock()
        .ok()
        .and_then(|svc| svc.runtime.clone());
    if let Some(ref rt) = teardown_rt {
        rt.stop_and_join_workarea_setup();
        if let Ok(mut host) = secondary_menubar_host.lock() {
            host.detach_all(rt);
        }
    }
    drop(teardown_rt);
    drop(live_services);
    drop(secondary_menubar_host);
    drop(apps_launcher_controller);
    drop(popover_controller);
    drop(spotlight_controller);
    drop(dock_compositor);
    drop(menubar_compositor);
    drop(_explorer_guard);

    // Unconditionally sweep the emergency restore registry on live exit so taskbar, desktop icons,
    // AppBar, and original primary monitor `SPI_GETWORKAREA` are ALWAYS restored.
    if !is_headless {
        emergency_restore_all();
    }

    if let Err(err) = run_result {
        eprintln!("[shell-app] runtime exited with error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod allocator_tests {
    use std::alloc::{GlobalAlloc, Layout};

    #[test]
    fn mimalloc_global_allocator_handles_aligned_and_cross_thread_allocations() {
        let small: Vec<u8> = (0..1024).map(|i| (i & 0xFF) as u8).collect();
        assert_eq!(small.len(), 1024);

        let large = vec![0xA5u8; 2 * 1024 * 1024];
        assert_eq!(large[0], 0xA5);
        assert_eq!(large[large.len() - 1], 0xA5);

        // Exercise cross-thread free path (mimalloc deferred thread-local free list).
        let handle = std::thread::spawn(move || {
            assert_eq!(small[1023], 0xFF);
            drop(small);
            drop(large);
            vec![42u64; 4096]
        });
        let returned = handle.join().expect("allocator worker thread");
        assert_eq!(returned.len(), 4096);
        assert_eq!(returned[0], 42);

        // Exercise high-alignment allocation directly on GLOBAL.
        let layout = Layout::from_size_align(4096, 256).expect("valid layout");
        // SAFETY: `layout` has non-zero size and power-of-two alignment; matching `dealloc` follows.
        unsafe {
            let ptr = super::GLOBAL.alloc_zeroed(layout);
            assert!(!ptr.is_null());
            assert_eq!((ptr as usize) % 256, 0);
            assert_eq!(*ptr, 0);
            super::GLOBAL.dealloc(ptr, layout);
        }
    }
}

#[cfg(test)]
mod three_monitor_core_tests {
    use super::*;

    #[test]
    fn dock_backdrop_region_clips_strictly_at_canvas_bottom_during_retraction() {
        let canvas_h = 156.0_f32;
        let resting = DockBoundsDip {
            x: 100.0,
            y: 86.0,
            width: 640.0,
            height: 64.0,
            radius: 18.0,
        };
        let visible_reg = dock_backdrop_region(resting, canvas_h, 1.5).expect("visible backdrop");
        assert!(visible_reg.y + visible_reg.height <= canvas_h + 1e-3);

        // Mid-retraction (translate_y pushes pill partially past canvas bottom): backdrop must
        // clip strictly to canvas_h (0 px bleed into bottom secondary monitor).
        let mid_retract = DockBoundsDip {
            y: 120.0,
            ..resting
        };
        let clipped_reg =
            dock_backdrop_region(mid_retract, canvas_h, 1.5).expect("clipped backdrop");
        assert!(
            clipped_reg.y + clipped_reg.height <= canvas_h + 1e-3,
            "mid-retract backdrop bottom {} exceeded canvas_h {}",
            clipped_reg.y + clipped_reg.height,
            canvas_h
        );

        // Fully retracted below canvas_h: returns None so HostBackdrop is hidden completely.
        let hidden = DockBoundsDip {
            y: canvas_h + 20.0,
            ..resting
        };
        assert!(dock_backdrop_region(hidden, canvas_h, 1.5).is_none());
    }

    #[test]
    fn dock_compositor_metadata_update_handles_mixed_dpi_and_negative_x_without_locking_swp() {
        let mut comp = DockCompositorState::new();
        let left_metrics = MonitorMetrics::from_raw(-1920, 0, 0, 1080, 96);
        let left_layout = compute_monitor_shell_layout(left_metrics, 9, DockLayoutConfig::default());
        let (x, y, w, h) = left_layout
            .dock_hwnd_target_rect_px()
            .expect("valid left target rect");
        assert!(x >= -1920 && x + w <= 0);
        assert_eq!(y + h, 1080);

        comp.apply_layout_metadata_only(left_layout, (x, y), (w, h), 1.0);
        assert_eq!(comp.window_pos_px, (x, y));
        assert_eq!(comp.window_size_px, (w, h));
        assert!((comp.dpi_scale - 1.0).abs() < 1e-4);

        // Invalid zero/oversized dimensions must be rejected cleanly before SetWindowPos.
        assert!(!validate_surface_size_px(0, 100));
        assert!(!validate_surface_size_px(100, 0));
        assert!(!validate_surface_size_px(16_385, 100));
        assert!(validate_surface_size_px(w as u32, h as u32));
        assert!(!atomic_set_window_rect_px_unlocked(0, x, y, w, h, true));
    }

    #[test]
    fn tray_menubar_bottom_6dip_horizontal_glide_does_not_false_match_inside_popup() {
        let mut detector = ExternalTrayPopupDetector::new();
        let key = TrayStableKey::normalize_raw(r"c:\program files\argus\argusmonitor.exe#1");
        let mut tree = HashSet::new();
        tree.insert(4100);
        detector.begin_hover(key, 4100, 0x4100, tree, &[]);

        // MenuBar is `[0, 0, 1920, 28]` at 1.0x DPI, and custom flyout is flush against its
        // bottom edge (`top == 28`).
        let menubar_1x = ScreenRectPx::new(0, 0, 1920, 28);
        let icon_rect_1x = ScreenRectPx::new(1720, 0, 1744, 28);
        let flush_popup = shell_win32::TopLevelWindowInfo {
            hwnd: 0x9901,
            pid: 4100,
            owner_hwnd: 0x4100,
            rect: ScreenRectPx::new(1580, 28, 1880, 260),
            style: shell_win32::TRAY_POPUP_WS_POPUP,
            ex_style: shell_win32::TRAY_POPUP_WS_EX_TOOLWINDOW,
            is_visible: true,
            cloaked: 0,
            is_menu_class: false,
        };
        let geo = HoverGeoContext {
            icon_rect_px: icon_rect_1x,
            cursor_px: (1732, 14),
            menubar_rect_px: menubar_1x,
            dpi_scale: 1.0,
        };
        assert!(detector.evaluate(&[flush_popup], geo).is_some());

        let margin_px = 6;
        // Horizontal glide along the bottom 6 DIP of the MenuBar (`y = 24..27`): raw margin expands
        // upward into `[22, 28)`, so the helper MUST return `false` to prevent suppressing
        // `NIN_POPUPCLOSE` while moving horizontally toward adjacent icons / Control Center / Clock.
        assert!(detector.is_cursor_inside_active_popup_with_margin((1760, 24), margin_px));
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1760, 24),
            menubar_1x,
            margin_px
        ));
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1820, 27),
            menubar_1x,
            margin_px
        ));

        // Crossing downward past `menubar.bottom` (`y >= 28`) across a small seam or inside the
        // flyout MUST return `true` so `NIN_POPUPCLOSE` stays protected.
        assert!(is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1732, 28),
            menubar_1x,
            margin_px
        ));
        assert!(is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1732, 120),
            menubar_1x,
            margin_px
        ));

        // Moving outside both MenuBar and flyout returns `false`.
        assert!(!is_cursor_inside_tray_popup_below_menubar(
            &detector,
            (1100, 600),
            menubar_1x,
            margin_px
        ));
    }
}
