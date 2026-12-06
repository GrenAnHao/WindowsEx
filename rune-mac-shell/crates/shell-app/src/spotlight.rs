//! `Alt + Space` macOS Spotlight Search window controller: multi-monitor trigger resolution
//! (explicit MenuBar `HMONITOR` or live cursor `MonitorFromPoint(GetCursorPos())` with
//! foreground-window fallback), negative-coordinate & mixed-DPI adaptive centering, seamless
//! cross-monitor relocation vs same-monitor toggle close, lock-free atomic `SetWindowPos`,
//! `FocusDismissSubclass` auto-dismiss on `WA_INACTIVE`, dynamic height resize synced with
//! `BackdropStyle::popover()` `HostBackdropController`, live calculator, bilingual commands,
//! and result/command execution.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, FocusDismissSubclass, HostBackdropController, MAX_SAFE_WINDOW_EXTENT_PX,
    MenuSurfaceSubclass, POPOVER_EDGE_MARGIN_DIP, PendingDpiSlot, RectPx, RepositionGuard,
    configure_spotlight_window, get_hwnd_dpi_scale, get_window_rect_px, hide_overlay_window,
    notify_window_geometry_sync, reposition_window_px_atomic, show_spotlight_window,
    show_spotlight_window_with_margin,
};
use shell_ui::{
    POPOVER_SHADOW_MARGIN_DIP, SPOTLIGHT_CALC_ROW_HEIGHT_DIP, SPOTLIGHT_CORNER_RADIUS_DIP,
    SPOTLIGHT_LIST_PADDING_DIP, SPOTLIGHT_MAX_VISIBLE_RESULTS, SPOTLIGHT_RESULT_ROW_HEIGHT_DIP,
    SPOTLIGHT_RESULTS_ROW_GAP_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_TOP_RATIO,
    SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, UiLocale,
};
use shell_win32::{
    AppCategory, CMD_EMPTY_RECYCLE_BIN, CMD_LOCK_SCREEN, CMD_QUIT_SHELL, CMD_SLEEP,
    CMD_SYSTEM_SETTINGS, CMD_TASK_MANAGER, CMD_TOGGLE_DOCK_AUTOHIDE, CMD_TOGGLE_LANGUAGE, ComGuard,
    DisplayDescriptor, MonitorMetrics, MonitorTopology, SpotlightEntry, SpotlightItemKind,
    allow_set_foreground_window_any, builtin_commands_localized, copy_text_to_clipboard,
    empty_recycle_bin, evaluate_calculator, filter_and_rank_apps, get_cursor_pos_px,
    lock_workstation, log_warn, open_system_settings, open_task_manager, restore_or_reopen_hwnd,
    sleep_system,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::layout::ShellWindowLayout;
use crate::popovers::{PopoverController, apply_locale_everywhere};
use crate::state::{
    ShellRuntime, launch_app_entry_async, merge_shortcut_and_uwp_entries,
    should_load_uwp_logo_on_mta,
};
use crate::watchdog::{UiStage, enter_ui_stage};

const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

/// Pure state-machine decision when Spotlight is triggered on `target_hmonitor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightTriggerAction {
    /// Spotlight is currently closed: open centered on `hmonitor`.
    OpenOn(isize),
    /// Spotlight is already open on a DIFFERENT monitor: do NOT close it — seamlessly relocate,
    /// rescale for the target monitor's effective DPI, and re-focus its search input on `hmonitor`.
    RelocateTo(isize),
    /// Spotlight is already open on the SAME monitor: toggle it closed.
    Close,
}

/// Pure transition deciding whether triggering Spotlight on `target_hmonitor` should open,
/// cross-monitor relocate, or close Spotlight.
#[inline]
pub const fn decide_spotlight_trigger_action(
    is_open: bool,
    active_monitor: Option<isize>,
    target_hmonitor: isize,
) -> SpotlightTriggerAction {
    if !is_open {
        return SpotlightTriggerAction::OpenOn(target_hmonitor);
    }
    match active_monitor {
        Some(active) if active == target_hmonitor => SpotlightTriggerAction::Close,
        Some(_) => SpotlightTriggerAction::RelocateTo(target_hmonitor),
        None if target_hmonitor != 0 => SpotlightTriggerAction::RelocateTo(target_hmonitor),
        None => SpotlightTriggerAction::Close,
    }
}

/// Complete physical & logical geometry computed for presenting Spotlight on a target display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpotlightPlacementPx {
    pub monitor_hmonitor: isize,
    pub dpi: u32,
    pub dpi_scale: f32,
    pub shadow_margin_dip: f32,
    pub shadow_margin_px: i32,
    /// Inner Spotlight card rectangle in virtual-desktop physical screen pixels.
    pub card_rect_px: RectPx,
    /// Outer Spotlight HWND rectangle (including transparent shadow margin) in virtual-desktop
    /// physical screen pixels, safely clamped within `target_monitor.rc_monitor`.
    pub outer_rect_px: RectPx,
    /// Interactive card rectangle strictly in local client physical pixels
    /// `(shadow_margin_px, shadow_margin_px, shadow_margin_px + card_w, shadow_margin_px + card_h)`.
    pub inner_card_client_rect_px: RectPx,
    /// Logical DIP offset of the inner card inside the outer HWND.
    pub card_offset_dip: (f32, f32),
    /// Logical DIP size of the outer HWND.
    pub outer_size_dip: (f32, f32),
    /// Logical DIP size of the inner Spotlight card.
    pub card_size_dip: (f32, f32),
}

#[inline]
fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.max(0.5)
    } else {
        1.0
    }
}

/// Pure offline target-monitor resolver for Spotlight triggers.
///
/// Priority order:
/// 1. `explicit_monitor`: non-zero `Some(hmon)` present in `topology` always takes precedence
///    (Path A: clicking the Search icon / Workspace entry on a specific display's `MenuBar`).
/// 2. `cursor_pos`: `Some((x, y))` resolves the monitor containing `(x, y)` (supporting negative
///    left-secondary coordinates and positive-Y bottom-secondary coordinates), or the nearest
///    monitor when `(x, y)` falls outside all rects (`MONITOR_DEFAULTTONEAREST` semantics).
/// 3. Primary display fallback (`topology.primary()`).
#[allow(dead_code)]
pub fn resolve_spotlight_target_monitor(
    explicit_monitor: Option<isize>,
    cursor_pos: Option<(i32, i32)>,
    topology: &MonitorTopology,
) -> Option<DisplayDescriptor> {
    resolve_spotlight_target_monitor_with_fallback(explicit_monitor, cursor_pos, None, topology)
}

/// Extended pure offline target-monitor resolver including the foreground-window monitor fallback
/// used strictly when `explicit_monitor` is absent AND `GetCursorPos` is unavailable.
///
/// Priority order: `explicit_monitor` -> `cursor_pos` -> `foreground_monitor` -> `topology.primary()`.
pub fn resolve_spotlight_target_monitor_with_fallback(
    explicit_monitor: Option<isize>,
    cursor_pos: Option<(i32, i32)>,
    foreground_monitor: Option<isize>,
    topology: &MonitorTopology,
) -> Option<DisplayDescriptor> {
    if let Some(hmon) = explicit_monitor.filter(|&h| h != 0)
        && let Some(&desc) = topology.find_by_hmonitor(hmon)
    {
        return Some(desc);
    }

    if let Some((cx, cy)) = cursor_pos {
        if let Some(&desc) = topology.monitor_at_point(cx, cy) {
            return Some(desc);
        }
        if let Some(nearest) = nearest_monitor_to_point(cx, cy, topology) {
            return Some(nearest);
        }
    }

    if let Some(fg_hmon) = foreground_monitor.filter(|&h| h != 0)
        && let Some(&desc) = topology.find_by_hmonitor(fg_hmon)
    {
        return Some(desc);
    }

    topology.primary().copied()
}

fn nearest_monitor_to_point(x: i32, y: i32, topology: &MonitorTopology) -> Option<DisplayDescriptor> {
    let x64 = i64::from(x);
    let y64 = i64::from(y);
    topology
        .monitors()
        .iter()
        .copied()
        .min_by_key(|desc| {
            let (left, top, right, bottom) = desc.metrics.monitor_rect_px();
            let l64 = i64::from(left);
            let t64 = i64::from(top);
            let r64 = i64::from(right.saturating_sub(1).max(left));
            let b64 = i64::from(bottom.saturating_sub(1).max(top));
            let dx = if x64 < l64 {
                l64 - x64
            } else if x64 > r64 {
                x64 - r64
            } else {
                0
            };
            let dy = if y64 < t64 {
                t64 - y64
            } else if y64 > b64 {
                y64 - b64
            } else {
                0
            };
            let dist_sq = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
            (dist_sq, !desc.is_primary, desc.hmonitor)
        })
}

/// Computes exact signed physical-pixel Spotlight placement on `monitor` at `monitor.metrics.scale`:
/// - Horizontally centered on `rc_monitor`: `x = rc_monitor.left + (rc_monitor.width() - win_w) / 2`
/// - Vertically anchored at the 20% golden visual line minus top shadow margin:
///   `y = rc_monitor.top + (rc_monitor.height() as f32 * 0.20).round() as i32 - shadow_top_px`
/// - Clamped safely within `rc_monitor` (guaranteeing `min <= max` before `.clamp`) with pure
///   signed `i32` / `f32` arithmetic supporting negative `left` and mixed DPI.
/// - Produces strictly local `(0, 0)`-based `inner_card_client_rect_px` with zero screen offset.
pub fn compute_spotlight_placement_for_monitor(
    card_size_dip: (f32, f32),
    shadow_margin_dip: f32,
    monitor: DisplayDescriptor,
) -> SpotlightPlacementPx {
    let dpi_scale = sanitize_scale(monitor.metrics.scale);
    let dpi = if monitor.metrics.dpi > 0 {
        monitor.metrics.dpi
    } else {
        (dpi_scale * 96.0).round().clamp(48.0, 960.0) as u32
    };
    let (mon_left, mon_top, mon_right, mon_bottom) = monitor.metrics.monitor_rect_px();
    let mon_w = mon_right.saturating_sub(mon_left).max(1);
    let mon_h = mon_bottom.saturating_sub(mon_top).max(1);

    let card_w_dip = if card_size_dip.0.is_finite() {
        card_size_dip.0.max(1.0)
    } else {
        SPOTLIGHT_WIDTH_DIP
    };
    let card_h_dip = if card_size_dip.1.is_finite() {
        card_size_dip.1.max(1.0)
    } else {
        SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0
    };
    let clean_shadow_dip = if shadow_margin_dip.is_finite() {
        shadow_margin_dip.max(0.0)
    } else {
        0.0
    };

    let card_w_px = (card_w_dip * dpi_scale).round().max(1.0) as i32;
    let card_h_px = (card_h_dip * dpi_scale).round().max(1.0) as i32;
    let shadow_margin_px = (clean_shadow_dip * dpi_scale).ceil() as i32;
    let win_w = card_w_px.saturating_add(shadow_margin_px.saturating_mul(2));
    let win_h = card_h_px.saturating_add(shadow_margin_px.saturating_mul(2));

    let edge_pad_px = if shadow_margin_px > 0 {
        0
    } else {
        (POPOVER_EDGE_MARGIN_DIP * dpi_scale).round().max(0.0) as i32
    };

    let raw_x = mon_left.saturating_add((mon_w - win_w) / 2);
    let min_x = mon_left.saturating_add(edge_pad_px);
    let max_x = mon_right
        .saturating_sub(edge_pad_px)
        .saturating_sub(win_w)
        .max(min_x);
    let outer_x = raw_x.clamp(min_x, max_x);

    let golden_top_offset_px = ((mon_h as f32) * SPOTLIGHT_TOP_RATIO).round() as i32;
    let raw_y = mon_top
        .saturating_add(golden_top_offset_px)
        .saturating_sub(shadow_margin_px);
    let min_y = mon_top.saturating_add(edge_pad_px);
    let max_y = mon_bottom
        .saturating_sub(edge_pad_px)
        .saturating_sub(win_h)
        .max(min_y);
    let outer_y = raw_y.clamp(min_y, max_y);

    let outer_rect_px = RectPx::new(
        outer_x,
        outer_y,
        outer_x.saturating_add(win_w),
        outer_y.saturating_add(win_h),
    );
    let card_left = outer_x.saturating_add(shadow_margin_px);
    let card_top = outer_y.saturating_add(shadow_margin_px);
    let card_rect_px = RectPx::new(
        card_left,
        card_top,
        card_left.saturating_add(card_w_px),
        card_top.saturating_add(card_h_px),
    );
    let inner_card_client_rect_px = RectPx::new(
        shadow_margin_px,
        shadow_margin_px,
        shadow_margin_px.saturating_add(card_w_px),
        shadow_margin_px.saturating_add(card_h_px),
    );
    let card_offset_dip = (
        shadow_margin_px as f32 / dpi_scale,
        shadow_margin_px as f32 / dpi_scale,
    );
    let outer_size_dip = (win_w as f32 / dpi_scale, win_h as f32 / dpi_scale);

    SpotlightPlacementPx {
        monitor_hmonitor: monitor.hmonitor,
        dpi,
        dpi_scale,
        shadow_margin_dip: clean_shadow_dip,
        shadow_margin_px,
        card_rect_px,
        outer_rect_px,
        inner_card_client_rect_px,
        card_offset_dip,
        outer_size_dip,
        card_size_dip: (card_w_dip, card_h_dip),
    }
}

fn display_descriptor_from_layout(
    layout: ShellWindowLayout,
    primary_hmonitor: isize,
) -> DisplayDescriptor {
    let left = layout.monitor_origin.0;
    let top = layout.monitor_origin.1;
    let w = (layout.monitor_size_px.0.min(i32::MAX as u32) as i32).max(1);
    let h = (layout.monitor_size_px.1.min(i32::MAX as u32) as i32).max(1);
    let dpi = (layout.scale * 96.0).round().clamp(48.0, 960.0) as u32;
    DisplayDescriptor {
        hmonitor: primary_hmonitor,
        metrics: MonitorMetrics::from_raw(left, top, left.saturating_add(w), top.saturating_add(h), dpi),
        is_primary: true,
    }
}

fn query_display_descriptor_for_hmonitor(hmon: isize) -> Option<DisplayDescriptor> {
    if hmon == 0 {
        return None;
    }
    let handle = HMONITOR(hmon as *mut c_void);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `cbSize` is initialized and `GetMonitorInfoW` validates `handle`.
    if !unsafe { GetMonitorInfoW(handle, &mut info).as_bool() } {
        return None;
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: `handle` passed `GetMonitorInfoW` above.
    let dpi = if unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x > 0
    {
        dpi_x
    } else {
        96
    };
    let is_primary = (info.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;
    let mut desc = DisplayDescriptor::from_raw(
        hmon,
        info.rcMonitor.left,
        info.rcMonitor.top,
        info.rcMonitor.right,
        info.rcMonitor.bottom,
        dpi,
        is_primary,
    );
    desc.metrics = desc.metrics.with_work_rect(
        info.rcWork.left,
        info.rcWork.top,
        info.rcWork.right,
        info.rcWork.bottom,
    );
    Some(desc)
}

fn query_live_hmonitor_from_point(cx: i32, cy: i32) -> Option<isize> {
    // SAFETY: `MonitorFromPoint` is a pure read-only Win32 monitor hit query.
    let hmon = unsafe { MonitorFromPoint(POINT { x: cx, y: cy }, MONITOR_DEFAULTTONEAREST) };
    (!hmon.is_invalid())
        .then_some(hmon.0 as isize)
        .filter(|&h| h != 0)
}

fn query_live_foreground_hmonitor() -> Option<isize> {
    // SAFETY: `GetForegroundWindow` and `MonitorFromWindow` are safe read-only queries.
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return None;
    }
    let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    (!hmon.is_invalid())
        .then_some(hmon.0 as isize)
        .filter(|&h| h != 0)
}

fn resolve_runtime_target_monitor(
    explicit_monitor: Option<isize>,
    runtime: &ShellRuntime,
) -> DisplayDescriptor {
    let cached_topo = runtime.current_monitor_topology();
    if runtime.is_headless {
        return resolve_spotlight_target_monitor_with_fallback(
            explicit_monitor,
            None,
            None,
            &cached_topo,
        )
        .unwrap_or_else(|| {
            display_descriptor_from_layout(runtime.current_layout(), runtime.primary_monitor_id())
        });
    }

    let live_topo = MonitorTopology::enumerate_live();
    let topo = if live_topo.is_empty() {
        cached_topo.clone()
    } else {
        live_topo
    };

    // Path A: explicit MenuBar HMONITOR always takes priority.
    if let Some(hmon) = explicit_monitor.filter(|&h| h != 0) {
        if let Some(&desc) = topo.find_by_hmonitor(hmon) {
            return desc;
        }
        if let Some(&desc) = cached_topo.find_by_hmonitor(hmon) {
            return desc;
        }
        if let Some(desc) = query_display_descriptor_for_hmonitor(hmon) {
            return desc;
        }
    }

    // Path B: live cursor monitor (`MonitorFromPoint(GetCursorPos(), MONITOR_DEFAULTTONEAREST)`).
    // Only when `GetCursorPos` fails do we fall back to `MonitorFromWindow(GetForegroundWindow())`.
    if let Some((cx, cy)) = get_cursor_pos_px() {
        if let Some(cursor_hmon) = query_live_hmonitor_from_point(cx, cy) {
            if let Some(&desc) = topo.find_by_hmonitor(cursor_hmon) {
                return desc;
            }
            if let Some(desc) = query_display_descriptor_for_hmonitor(cursor_hmon) {
                return desc;
            }
        }
        if let Some(desc) = resolve_spotlight_target_monitor(None, Some((cx, cy)), &topo) {
            return desc;
        }
    } else if let Some(fg_hmon) = query_live_foreground_hmonitor() {
        if let Some(&desc) = topo.find_by_hmonitor(fg_hmon) {
            return desc;
        }
        if let Some(desc) = query_display_descriptor_for_hmonitor(fg_hmon) {
            return desc;
        }
    }

    topo.primary()
        .copied()
        .or_else(|| cached_topo.primary().copied())
        .unwrap_or_else(|| {
            display_descriptor_from_layout(runtime.current_layout(), runtime.primary_monitor_id())
        })
}

/// Out-of-lock execution plan for atomic Win32 positioning, DPI synchronization, and
/// `HostBackdropController` presentation.
struct SpotlightPresentPlan {
    hwnd: isize,
    window_handle: Option<WindowHandle>,
    pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    placement: SpotlightPlacementPx,
    release_on_close: bool,
    reduce_transparency: bool,
    backdrop: Option<HostBackdropController>,
    err_ctx: &'static str,
}

/// Out-of-lock execution plan for hiding an open Spotlight HWND without holding `SpotlightController`.
struct SpotlightHidePlan {
    hwnd: isize,
    backdrop: Option<HostBackdropController>,
}

fn execute_present_plan(
    mut plan: SpotlightPresentPlan,
) -> (isize, Option<HostBackdropController>, bool) {
    let target_rect = if plan.release_on_close {
        plan.placement.outer_rect_px
    } else {
        plan.placement.card_rect_px
    };
    let target_w = target_rect.width();
    let target_h = target_rect.height();
    if target_w <= 0
        || target_h <= 0
        || target_w > MAX_SAFE_WINDOW_EXTENT_PX
        || target_h > MAX_SAFE_WINDOW_EXTENT_PX
    {
        eprintln!(
            "[shell-app] {}: invalid Spotlight extent ({target_w}x{target_h})",
            plan.err_ctx
        );
        return (plan.hwnd, plan.backdrop, false);
    }

    let target_scale = plan.placement.dpi_scale;
    let rune_scale = plan.window_handle.as_ref().and_then(WindowHandle::scale);
    let prev_hwnd_scale = get_hwnd_dpi_scale(plan.hwnd).max(0.5);

    // 1. Move & size atomically across monitors under `RepositionGuard` so Windows' synchronous
    //    cross-DPI `WM_DPICHANGED(suggested_rect)` cannot bounce or overwrite our exact centered
    //    20%-golden-line placement on the target display.
    let res = {
        let _reposition_guard = RepositionGuard::enter(plan.hwnd);
        if plan.release_on_close {
            let mut hidden_backdrop = None;
            let active_backdrop = if plan.reduce_transparency {
                if let Some(bd) = plan.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                &mut hidden_backdrop
            } else {
                &mut plan.backdrop
            };
            show_spotlight_window_with_margin(
                plan.hwnd,
                active_backdrop,
                plan.placement.outer_rect_px,
                plan.placement.card_offset_dip,
                plan.placement.card_size_dip,
                SPOTLIGHT_CORNER_RADIUS_DIP,
                target_scale,
            )
        } else {
            let backdrop = if plan.reduce_transparency {
                if let Some(bd) = plan.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                None
            } else {
                plan.backdrop.as_mut()
            };
            show_spotlight_window(
                plan.hwnd,
                plan.placement.card_rect_px,
                SPOTLIGHT_CORNER_RADIUS_DIP,
                target_scale,
                backdrop,
            )
        }
    };

    if let Err(err) = res {
        eprintln!("[shell-app] {}: {err}", plan.err_ctx);
        return (plan.hwnd, plan.backdrop, false);
    }

    // 2. Now that `RepositionGuard` has exited and `GetWindowRect` reflects the exact target
    //    monitor placement, drain any deferred `PendingDpiSlot` markers and synchronize winit/Rune
    //    DPI scale + swapchain extent cleanly outside all locks.
    let pending_dpi = plan
        .pending_dpi_slot
        .as_ref()
        .and_then(|slot| slot.take_pending_dpi_change());
    if let Some(slot) = plan.pending_dpi_slot.as_ref() {
        let _ = slot.take_pending_geometry_change();
    }

    let needs_dpi_sync = pending_dpi.is_some()
        || rune_scale
            .map(|s| (s as f32 - target_scale).abs() > 1e-3)
            .unwrap_or_else(|| (prev_hwnd_scale - target_scale).abs() > 1e-3);

    let _ = notify_window_geometry_sync(
        plan.hwnd,
        target_w,
        target_h,
        needs_dpi_sync.then_some(plan.placement.dpi),
    );

    // 3. If winit's `WM_DPICHANGED` handler rescaled the HWND away from `target_rect` while
    //    updating its cached `scale_factor`, re-assert exact `target_rect` atomically under
    //    `RepositionGuard` (now at matching DPI) and confirm exact `WM_SIZE` for the swapchain.
    if needs_dpi_sync && get_window_rect_px(plan.hwnd) != Some(target_rect) {
        let _ = reposition_window_px_atomic(
            plan.hwnd,
            target_rect.left,
            target_rect.top,
            target_w,
            target_h,
        );
        if let Some(slot) = plan.pending_dpi_slot.as_ref() {
            let _ = slot.take_pending_dpi_change();
            let _ = slot.take_pending_geometry_change();
        }
        let _ = notify_window_geometry_sync(plan.hwnd, target_w, target_h, None);
    }

    (plan.hwnd, plan.backdrop, true)
}

fn execute_hide_plan(mut plan: SpotlightHidePlan) -> (isize, Option<HostBackdropController>) {
    if plan.hwnd != 0
        && let Err(err) = hide_overlay_window(plan.hwnd, plan.backdrop.as_mut())
    {
        eprintln!("[shell-app] Spotlight hide_overlay_window failed: {err}");
    }
    (plan.hwnd, plan.backdrop)
}

/// Live Win32 compositor, focus-dismiss subclass, multi-monitor tracker, and result cache for
/// `SpotlightWindow`.
///
/// In live mode (`release_on_close = true`), `SpotlightWindow` uses Rune's
/// `.windowless().release_gpu_when_closed()` so zero SwapChain/Renderer/HostBackdrop or
/// temporary `64x64` search icon textures sit in memory while Spotlight is closed.
pub struct SpotlightController {
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    active_monitor: Option<isize>,
    active_descriptor: Option<DisplayDescriptor>,
    last_placement: Option<SpotlightPlacementPx>,
    surface_subclass: Option<MenuSurfaceSubclass>,
    backdrop: Option<HostBackdropController>,
    focus_subclass: Option<FocusDismissSubclass>,
    is_open: bool,
    is_open_flag: Arc<AtomicBool>,
    reduce_transparency: bool,
    query_gen: Arc<AtomicU64>,
    release_on_close: bool,
    pending_open_height_dip: Option<f32>,
    last_height_dip: f32,
    last_query: String,
    last_calc: Option<String>,
    current_entries: Vec<SpotlightEntry>,
}

impl SpotlightController {
    pub fn new(release_on_close: bool) -> Self {
        Self {
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            active_monitor: None,
            active_descriptor: None,
            last_placement: None,
            surface_subclass: None,
            backdrop: None,
            focus_subclass: None,
            is_open: false,
            is_open_flag: Arc::new(AtomicBool::new(false)),
            reduce_transparency: false,
            query_gen: Arc::new(AtomicU64::new(0)),
            release_on_close,
            pending_open_height_dip: None,
            last_height_dip: SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0,
            last_query: String::new(),
            last_calc: None,
            current_entries: Vec::new(),
        }
    }

    /// Clones the Rune `WindowHandle` and raw HWND for UI-thread scale resynchronization.
    pub(crate) fn window_handle_and_hwnd(&self) -> (Option<WindowHandle>, isize) {
        (self.window_handle.clone(), self.hwnd)
    }

    /// Returns the Win32 `HMONITOR` currently hosting an open Spotlight window, if any.
    #[allow(dead_code)]
    #[inline]
    pub fn active_monitor(&self) -> Option<isize> {
        self.active_monitor
    }

    /// Returns the full [`DisplayDescriptor`] currently hosting Spotlight, if any.
    #[allow(dead_code)]
    #[inline]
    pub fn active_descriptor(&self) -> Option<DisplayDescriptor> {
        self.active_descriptor
    }

    /// Returns the most recently computed [`SpotlightPlacementPx`] while Spotlight is open.
    #[allow(dead_code)]
    #[inline]
    pub fn last_placement(&self) -> Option<SpotlightPlacementPx> {
        self.last_placement
    }

    fn set_open_state(&mut self, open: bool) {
        self.is_open = open;
        self.is_open_flag.store(open, Ordering::Release);
    }

    #[inline]
    fn shadow_margin_dip(&self) -> f32 {
        if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        }
    }

    fn resolved_active_descriptor(&self, runtime: &ShellRuntime) -> DisplayDescriptor {
        if let Some(desc) = self.active_descriptor {
            if desc.hmonitor != 0 {
                if !runtime.is_headless {
                    let live = MonitorTopology::enumerate_live();
                    if let Some(&fresh) = live.find_by_hmonitor(desc.hmonitor) {
                        return fresh;
                    }
                    if let Some(fresh) = query_display_descriptor_for_hmonitor(desc.hmonitor) {
                        return fresh;
                    }
                } else if let Some(&fresh) = runtime
                    .current_monitor_topology()
                    .find_by_hmonitor(desc.hmonitor)
                {
                    return fresh;
                }
            }
            return desc;
        }
        resolve_runtime_target_monitor(self.active_monitor, runtime)
    }

    fn spawn_miss_icon_loader(
        &self,
        expected_gen: u64,
        entries: Vec<SpotlightEntry>,
        misses: Vec<(String, SpotlightEntry)>,
        calc: Option<String>,
        runtime: &Arc<ShellRuntime>,
    ) {
        if misses.is_empty() {
            return;
        }
        let mut uwp_misses = Vec::new();
        let mut sta_misses = Vec::new();
        for (cache_key, entry) in misses {
            if should_load_uwp_logo_on_mta(
                entry.aumid.as_deref(),
                entry.icon_path.as_deref(),
                entry.launch_path.as_deref(),
            ) {
                uwp_misses.push((cache_key, entry));
            } else {
                sta_misses.push((cache_key, entry));
            }
        }

        // Strict MTA vs STA separation: WinRT UWP `GetLogo` runs ONLY on MTA thread pool.
        if !uwp_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let rt = Arc::clone(runtime);
            let entries_mta = entries.clone();
            let calc_mta = calc.clone();
            crate::os_services::thread_pool::submit_mta(move || {
                if !rt.icon_store.extract_spotlight_uwp_miss_icons_on_mta(&uwp_misses) {
                    return;
                }
                if gen_ref.load(Ordering::Acquire) != expected_gen
                    || !open_ref.load(Ordering::Acquire)
                {
                    return;
                }
                let (updated_items, _) =
                    rt.icon_store.build_spotlight_items_cached_only(&entries_mta);
                rt.spotlight_handle.update(move |state, _| {
                    if gen_ref.load(Ordering::Acquire) == expected_gen
                        && open_ref.load(Ordering::Acquire)
                    {
                        state.set_results(updated_items, calc_mta);
                    }
                });
            });
        }

        // Classic `.lnk` / `.exe` / HWND icons stay strictly on a dedicated STA thread.
        if !sta_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let rt = Arc::clone(runtime);
            thread::Builder::new()
                .name("shell-spotlight-icons".into())
                .spawn(move || {
                    let _com = ComGuard::init_sta();
                    if !rt.icon_store.extract_spotlight_miss_icons(&sta_misses) {
                        return;
                    }
                    if gen_ref.load(Ordering::Acquire) != expected_gen
                        || !open_ref.load(Ordering::Acquire)
                    {
                        return;
                    }
                    let (updated_items, _) =
                        rt.icon_store.build_spotlight_items_cached_only(&entries);
                    rt.spotlight_handle.update(move |state, _| {
                        if gen_ref.load(Ordering::Acquire) == expected_gen
                            && open_ref.load(Ordering::Acquire)
                        {
                            state.set_results(updated_items, calc);
                        }
                    });
                })
                .ok();
        }
    }

    fn install_window_hooks(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.register_own_hwnd(hwnd);

        if let Err(err) = configure_spotlight_window(hwnd) {
            eprintln!("[shell-app] Spotlight configure_spotlight_window failed: {err}");
        }
        match MenuSurfaceSubclass::install(hwnd, true, None, None) {
            Ok(sub) => self.surface_subclass = Some(sub),
            Err(err) => eprintln!("[shell-app] Spotlight MenuSurfaceSubclass failed: {err}"),
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);

        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover()) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Spotlight HostBackdrop fell back to raw HostBackdropBrush"
                    );
                }
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Spotlight HostBackdropController failed: {err}"),
        }

        let self_weak = Arc::downgrade(self_arc);
        let rt_weak = Arc::downgrade(runtime);
        let on_focus_lost = Arc::new(move || {
            let Some(rt_ui) = rt_weak.upgrade() else {
                return;
            };
            let weak_ui = self_weak.clone();
            let rt_for_cb = Arc::clone(&rt_ui);
            rt_ui.spotlight_handle.update(move |state, _| {
                if let Some(ctrl_arc) = weak_ui.upgrade() {
                    Self::close_if_open_with_state(&ctrl_arc, state, &rt_for_cb);
                }
            });
        });

        match FocusDismissSubclass::install(hwnd, on_focus_lost) {
            Ok(sub) => {
                sub.set_enabled(false);
                self.focus_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] Spotlight FocusDismissSubclass failed: {err}"),
        }
    }

    fn prepare_present_plan(
        &mut self,
        target: DisplayDescriptor,
        height_dip: f32,
        err_ctx: &'static str,
    ) -> Option<SpotlightPresentPlan> {
        let placement = compute_spotlight_placement_for_monitor(
            (SPOTLIGHT_WIDTH_DIP, height_dip),
            self.shadow_margin_dip(),
            target,
        );
        self.active_monitor = Some(target.hmonitor);
        self.active_descriptor = Some(target);
        self.dpi_scale = placement.dpi_scale;
        self.last_height_dip = height_dip;
        self.last_placement = Some(placement);

        if self.hwnd == 0 {
            return None;
        }

        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_paint_suppressed(false);
            if self.release_on_close {
                sub.set_interactive_client_rect(Some(placement.inner_card_client_rect_px));
            } else {
                sub.set_interactive_client_rect(None);
            }
        }

        let pending_dpi_slot = self
            .surface_subclass
            .as_ref()
            .map(MenuSurfaceSubclass::pending_dpi_slot);

        Some(SpotlightPresentPlan {
            hwnd: self.hwnd,
            window_handle: self.window_handle.clone(),
            pending_dpi_slot,
            placement,
            release_on_close: self.release_on_close,
            reduce_transparency: self.reduce_transparency,
            backdrop: self.backdrop.take(),
            err_ctx,
        })
    }

    fn finish_present_plan(
        &mut self,
        plan_hwnd: isize,
        backdrop: Option<HostBackdropController>,
        ok: bool,
        mark_open: bool,
    ) {
        if self.hwnd != plan_hwnd {
            return;
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            let _ = sub.take_pending_dpi_change();
            let _ = sub.take_pending_geometry_change();
        }
        self.backdrop = backdrop;
        if ok && mark_open {
            self.set_open_state(true);
        }
        if self.is_open
            && let Some(sub) = self.focus_subclass.as_ref()
        {
            sub.set_enabled(true);
        }
    }

    fn finish_hide_plan(&mut self, plan_hwnd: isize, backdrop: Option<HostBackdropController>) {
        if self.hwnd == plan_hwnd {
            self.backdrop = backdrop;
        }
    }

    /// Lock-free variant of [`Self::attach_hwnd`]: drops `Mutex<SpotlightController>` BEFORE
    /// executing atomic `SetWindowPos` / `sync_window_dpi_scale` / `hide_overlay_window`.
    #[allow(dead_code)]
    pub fn attach_hwnd_arc(
        spotlight: &Arc<Mutex<Self>>,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
    ) {
        enum PostAttach {
            Present(SpotlightPresentPlan),
            HideStale(SpotlightHidePlan, bool),
            None,
        }

        let post = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.install_window_hooks(handle, hwnd, runtime, spotlight);
            if let Some(height_dip) = ctrl.pending_open_height_dip.take() {
                let target = ctrl.resolved_active_descriptor(runtime);
                match ctrl.prepare_present_plan(target, height_dip, "show_spotlight_window failed")
                {
                    Some(plan) => PostAttach::Present(plan),
                    None => PostAttach::None,
                }
            } else if !ctrl.is_open {
                if let Some(sub) = ctrl.surface_subclass.as_ref() {
                    sub.set_paint_suppressed(true);
                }
                let plan = SpotlightHidePlan {
                    hwnd,
                    backdrop: ctrl.backdrop.take(),
                };
                PostAttach::HideStale(plan, ctrl.release_on_close)
            } else {
                PostAttach::None
            }
        };

        match post {
            PostAttach::Present(plan) => {
                let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                if let Ok(mut ctrl) = spotlight.lock() {
                    ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                }
            }
            PostAttach::HideStale(plan, release_on_close) => {
                let (plan_hwnd, backdrop) = execute_hide_plan(plan);
                if let Ok(mut ctrl) = spotlight.lock() {
                    ctrl.finish_hide_plan(plan_hwnd, backdrop);
                }
                if release_on_close {
                    runtime.spotlight_handle.hide();
                }
            }
            PostAttach::None => {}
        }
    }

    /// Configures a newly created (or lazily recreated) `SpotlightWindow` HWND (focusable),
    /// attaches `HostBackdropController` with `BackdropStyle::popover()`, installs
    /// `FocusDismissSubclass`, and completes any pending open request.
    #[allow(dead_code)]
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.install_window_hooks(handle, hwnd, runtime, self_arc);

        if let Some(height_dip) = self.pending_open_height_dip.take() {
            let target = self.resolved_active_descriptor(runtime);
            self.show_on_descriptor(target, height_dip);
        } else if !self.is_open {
            // Stale creation: Spotlight closed before `Host::create` ran.
            if let Some(sub) = self.surface_subclass.as_ref() {
                sub.set_paint_suppressed(true);
            }
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.spotlight_handle.hide();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` drops the
    /// underlying Win32 HWND + DX12 SwapChain.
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
        if !self.is_open {
            self.active_monitor = None;
            self.active_descriptor = None;
            self.last_placement = None;
        }
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Lock-free variant of [`Self::refresh_locale`]: executes any dynamic height `SetWindowPos`
    /// completely outside `Mutex<SpotlightController>`.
    #[allow(dead_code)]
    pub fn refresh_locale_arc(
        spotlight: &Arc<Mutex<Self>>,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
    ) {
        let plan_opt = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_refresh_locale(locale, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
    }

    fn prepare_refresh_locale(
        &mut self,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightPresentPlan> {
        if !self.is_open {
            runtime.spotlight_handle.update(move |state, _| {
                state.set_locale(locale);
            });
            return None;
        }

        let query = self.last_query.clone();
        let (entries, calc) = compute_ranked_entries(&query, runtime);
        let new_height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();

        let calc_for_ui = calc.clone();
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_results(ui_items, calc_for_ui);
        });
        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        if self.hwnd != 0 && (new_height_dip - self.last_height_dip).abs() > 0.5 {
            let target = self.resolved_active_descriptor(runtime);
            self.prepare_present_plan(
                target,
                new_height_dip,
                "Spotlight resize show_spotlight_window failed",
            )
        } else {
            None
        }
    }

    /// Synchronizes `SpotlightState`'s locale and, if Spotlight is currently open, re-queries
    /// localized results and adjusts window height in-place on the active monitor.
    #[allow(dead_code)]
    pub fn refresh_locale(&mut self, locale: UiLocale, runtime: &Arc<ShellRuntime>) {
        if let Some(plan) = self.prepare_refresh_locale(locale, runtime) {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, false);
        }
    }

    /// Monitor-aware, lock-free Spotlight trigger when `SpotlightState` is already borrowed
    /// inside `spotlight_handle.update(...)` (recommended for the global hotkey `Alt+Space` with
    /// `explicit_monitor = None`, or MenuBar click with `explicit_monitor = Some(hmonitor)`).
    ///
    /// Behavior:
    /// - Closed -> [`SpotlightTriggerAction::OpenOn`]: opens centered on the target display.
    /// - Open on a DIFFERENT monitor -> [`SpotlightTriggerAction::RelocateTo`]: seamlessly moves,
    ///   rescales for the target display's DPI, and re-focuses the search input without closing.
    /// - Open on the SAME monitor -> [`SpotlightTriggerAction::Close`]: toggles Spotlight closed.
    ///
    /// All Win32 `SetWindowPos`, `sync_window_dpi_scale`, and `ShowWindow(SW_HIDE)` calls execute
    /// strictly **outside** `Mutex<SpotlightController>` and `Mutex<PopoverController>`.
    #[allow(dead_code)]
    pub fn trigger_with_state(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let action = {
            let Ok(ctrl) = spotlight.lock() else {
                return SpotlightTriggerAction::Close;
            };
            decide_spotlight_trigger_action(ctrl.is_open, ctrl.active_monitor, target.hmonitor)
        };

        match action {
            SpotlightTriggerAction::Close => {
                Self::close_with_state_arc(spotlight, state, runtime);
                SpotlightTriggerAction::Close
            }
            SpotlightTriggerAction::OpenOn(_) => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = {
                    let Ok(mut ctrl) = spotlight.lock() else {
                        return action;
                    };
                    if ctrl.hwnd == 0 && !ctrl.release_on_close {
                        return action;
                    }
                    ctrl.prepare_open_with_state(target, state, runtime)
                };
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                if let Some(pos) = pending_pos {
                    runtime.spotlight_handle.set_position(pos);
                    runtime.spotlight_handle.open();
                } else if let Some(plan) = plan_opt {
                    runtime.spotlight_handle.open();
                    let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                    if let Ok(mut ctrl) = spotlight.lock() {
                        ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                    }
                }
                action
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = {
                    let Ok(mut ctrl) = spotlight.lock() else {
                        return action;
                    };
                    ctrl.prepare_relocate_with_state(target, state, runtime)
                };
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                if let Some(pos) = pending_pos {
                    runtime.spotlight_handle.set_position(pos);
                    runtime.spotlight_handle.open();
                } else if let Some(plan) = plan_opt {
                    runtime.spotlight_handle.open();
                    let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                    if let Ok(mut ctrl) = spotlight.lock() {
                        ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                    }
                }
                action
            }
        }
    }

    /// Monitor-aware, lock-free Spotlight trigger for callers on the UI thread that do NOT hold
    /// `&mut SpotlightState` (e.g. clicking the Search icon on any primary or secondary `MenuBar`
    /// with `explicit_monitor = Some(ctx.monitor_id)`).
    ///
    /// Applies the full `OpenOn` / `RelocateTo` / `Close` state machine and executes all Win32
    /// `SetWindowPos` / `sync_window_dpi_scale` / `ShowWindow` calls strictly outside locks.
    #[allow(dead_code)]
    pub fn trigger_on_monitor(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let action = {
            let Ok(ctrl) = spotlight.lock() else {
                return SpotlightTriggerAction::Close;
            };
            decide_spotlight_trigger_action(ctrl.is_open, ctrl.active_monitor, target.hmonitor)
        };

        match action {
            SpotlightTriggerAction::Close => {
                Self::close_arc(spotlight, runtime);
                SpotlightTriggerAction::Close
            }
            SpotlightTriggerAction::OpenOn(_) => {
                Self::run_open_on_descriptor(spotlight, target, runtime, popovers);
                action
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                Self::run_relocate_to_descriptor(spotlight, target, runtime, popovers);
                action
            }
        }
    }

    /// Opens Spotlight on `explicit_monitor` (or cursor monitor when `None`), or seamlessly
    /// relocates/refocuses it there if already open — never closes on an explicit Open command
    /// such as the Workspace menu `"ws:spotlight"` item.
    #[allow(dead_code)]
    pub fn open_on_monitor(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let was_open = spotlight.lock().map(|c| c.is_open).unwrap_or(false);
        if was_open {
            Self::run_relocate_to_descriptor(spotlight, target, runtime, popovers);
            SpotlightTriggerAction::RelocateTo(target.hmonitor)
        } else {
            Self::run_open_on_descriptor(spotlight, target, runtime, popovers);
            SpotlightTriggerAction::OpenOn(target.hmonitor)
        }
    }

    fn run_open_on_descriptor(
        spotlight: &Arc<Mutex<Self>>,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let (plan_opt, pending_pos) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            if ctrl.hwnd == 0 && !ctrl.release_on_close {
                return;
            }
            ctrl.prepare_open_async_state(target, runtime)
        };
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
            }
        }
    }

    fn run_relocate_to_descriptor(
        spotlight: &Arc<Mutex<Self>>,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let (plan_opt, pending_pos) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_relocate_async_state(target, runtime)
        };
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
            }
        }
    }

    fn prepare_open_with_state(
        &mut self,
        target: DisplayDescriptor,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        self.last_query.clear();
        let (entries, calc) = compute_ranked_entries("", runtime);
        let height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();
        self.last_height_dip = height_dip;

        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = active_rt;
        state.set_locale(runtime.locale());
        state.set_shadow_margin_dip(shadow_margin);
        state.set_motion_config(active_cfg);
        state.set_reduce_motion(active_rm);
        state.set_reduce_transparency(active_rt);
        state.reset_for_open();
        state.set_results(ui_items, calc.clone());

        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_relocate_with_state(
        &mut self,
        target: DisplayDescriptor,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = active_rt;

        state.set_locale(runtime.locale());
        state.set_shadow_margin_dip(shadow_margin);
        state.set_motion_config(active_cfg);
        state.set_reduce_motion(active_rm);
        state.set_reduce_transparency(active_rt);
        state.is_open = true;
        state.query.focused = true;

        let height_dip = self.last_height_dip.max(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0);
        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_open_async_state(
        &mut self,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        self.last_query.clear();
        let locale = runtime.locale();
        let (entries, calc) = compute_ranked_entries("", runtime);
        let height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();
        self.last_height_dip = height_dip;

        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = active_rt;
        let calc_for_ui = calc.clone();
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.reset_for_open();
            state.set_results(ui_items, calc_for_ui);
        });
        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_relocate_async_state(
        &mut self,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        let locale = runtime.locale();
        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = active_rt;
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.is_open = true;
            state.query.focused = true;
        });

        let height_dip = self.last_height_dip.max(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0);
        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_show_or_pending(
        &mut self,
        target: DisplayDescriptor,
        height_dip: f32,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        if self.hwnd == 0 {
            let placement = compute_spotlight_placement_for_monitor(
                (SPOTLIGHT_WIDTH_DIP, height_dip),
                self.shadow_margin_dip(),
                target,
            );
            self.active_monitor = Some(target.hmonitor);
            self.active_descriptor = Some(target);
            self.dpi_scale = placement.dpi_scale;
            self.last_height_dip = height_dip;
            self.last_placement = Some(placement);
            self.pending_open_height_dip = Some(height_dip);
            self.set_open_state(true);
            let outer_pos = if self.release_on_close {
                (placement.outer_rect_px.left, placement.outer_rect_px.top)
            } else {
                (placement.card_rect_px.left, placement.card_rect_px.top)
            };
            return (None, Some(outer_pos));
        }

        let plan =
            self.prepare_present_plan(target, height_dip, "show_spotlight_window failed");
        (plan, None)
    }

    /// Toggles Spotlight on the live cursor/foreground monitor (closing only on same-monitor
    /// repeat trigger, relocating seamlessly across displays).
    #[allow(dead_code)]
    pub fn toggle_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(None, runtime);
        match decide_spotlight_trigger_action(self.is_open, self.active_monitor, target.hmonitor) {
            SpotlightTriggerAction::Close => {
                self.close_with_state(state, runtime);
            }
            SpotlightTriggerAction::OpenOn(_) => {
                if self.hwnd == 0 && !self.release_on_close {
                    return;
                }
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = self.prepare_open_with_state(target, state, runtime);
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                self.commit_show_inline(plan_opt, pending_pos, runtime);
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) =
                    self.prepare_relocate_with_state(target, state, runtime);
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                self.commit_show_inline(plan_opt, pending_pos, runtime);
            }
        }
    }

    /// Opens Spotlight synchronously on the owning Rune UI thread when `SpotlightState` is
    /// already borrowed inside `spotlight_handle.update(...)`.
    #[allow(dead_code)]
    pub fn open_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let target = resolve_runtime_target_monitor(None, runtime);
        let (plan_opt, pending_pos) = self.prepare_open_with_state(target, state, runtime);
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        self.commit_show_inline(plan_opt, pending_pos, runtime);
    }

    /// Opens Spotlight on the live cursor/foreground monitor, resets query, populates initial
    /// results, acquires keyboard focus, and enables `FocusDismissSubclass`.
    #[allow(dead_code)]
    pub fn open(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        _self_arc: &Arc<Mutex<Self>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let target = resolve_runtime_target_monitor(None, runtime);
        let (plan_opt, pending_pos) = self.prepare_open_async_state(target, runtime);
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        self.commit_show_inline(plan_opt, pending_pos, runtime);
    }

    #[allow(dead_code)]
    fn commit_show_inline(
        &mut self,
        plan_opt: Option<SpotlightPresentPlan>,
        pending_pos: Option<(i32, i32)>,
        runtime: &ShellRuntime,
    ) {
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, true);
        }
    }

    #[allow(dead_code)]
    fn show_on_descriptor(&mut self, target: DisplayDescriptor, height_dip: f32) {
        let Some(plan) =
            self.prepare_present_plan(target, height_dip, "show_spotlight_window failed")
        else {
            return;
        };
        let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
        self.finish_present_plan(plan_hwnd, backdrop, ok, true);
    }

    fn prepare_close_state(&mut self) -> (bool, Option<SpotlightHidePlan>) {
        let was_open = self.is_open || self.pending_open_height_dip.is_some() || self.hwnd != 0;
        self.set_open_state(false);
        self.active_monitor = None;
        self.active_descriptor = None;
        self.last_placement = None;
        self.query_gen.fetch_add(1, Ordering::AcqRel);
        self.pending_open_height_dip = None;
        self.last_query.clear();
        self.last_calc = None;
        self.current_entries.clear();
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_paint_suppressed(true);
        }
        let hide_plan = if was_open && self.hwnd != 0 {
            Some(SpotlightHidePlan {
                hwnd: self.hwnd,
                backdrop: self.backdrop.take(),
            })
        } else {
            None
        };
        (was_open, hide_plan)
    }

    fn close_if_open_with_state(
        spotlight: &Arc<Mutex<Self>>,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let is_open = spotlight.lock().map(|c| c.is_open).unwrap_or(false);
        if is_open {
            Self::close_with_state_arc(spotlight, state, runtime);
        }
    }

    fn close_with_state_arc(
        spotlight: &Arc<Mutex<Self>>,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let hide_plan = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_close_state().1
        };
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_hide_plan(plan_hwnd, backdrop);
            }
        }
        runtime.spotlight_handle.hide();
        state.close();
        runtime.icon_store.clear_spotlight_icons();
    }

    /// Lock-free variant of [`Self::close`]: drops `Mutex<SpotlightController>` BEFORE calling
    /// `hide_overlay_window` (`ShowWindow(SW_HIDE)`).
    pub fn close_arc(spotlight: &Arc<Mutex<Self>>, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (was_open, hide_plan) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_close_state()
        };
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_hide_plan(plan_hwnd, backdrop);
            }
        }
        if was_open {
            runtime.spotlight_handle.hide();
            runtime.spotlight_handle.update(|state, _| {
                state.close();
            });
            runtime.icon_store.clear_spotlight_icons();
        }
    }

    /// Hides Spotlight synchronously on the Rune UI thread when `SpotlightState` is borrowed,
    /// clearing temporary `64x64` Spotlight icon textures and releasing GPU surfaces in live mode.
    #[allow(dead_code)]
    pub fn close_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (_, hide_plan) = self.prepare_close_state();
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            self.finish_hide_plan(plan_hwnd, backdrop);
        }
        runtime.spotlight_handle.hide();
        state.close();
        runtime.icon_store.clear_spotlight_icons();
    }

    /// Hides Spotlight, releases temporary `64x64` search icons, and frees GPU surfaces in live mode.
    #[allow(dead_code)]
    pub fn close(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (was_open, hide_plan) = self.prepare_close_state();
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            self.finish_hide_plan(plan_hwnd, backdrop);
        }
        if was_open {
            runtime.spotlight_handle.hide();
            runtime.spotlight_handle.update(|state, _| {
                state.close();
            });
            runtime.icon_store.clear_spotlight_icons();
        }
    }

    /// Synchronous lock-free query update used inline inside `SpotlightCallbacks::on_query_change_sync`:
    /// updates controller entries & resizes the open window, returning `(items, calc)` directly to
    /// `SpotlightState` so typing + immediate `Enter` activates the fresh query result immediately.
    pub fn handle_query_change_sync_arc(
        spotlight: &Arc<Mutex<Self>>,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> (Vec<shell_ui::SpotlightResultItem>, Option<String>) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        let (ui_items, calc, plan_opt) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return (Vec::new(), None);
            };
            ctrl.prepare_query_change_inner(query, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
        (ui_items, calc)
    }

    /// Lock-free query update: resizes an open Spotlight window in-place on its active monitor
    /// strictly outside `Mutex<SpotlightController>`.
    #[allow(dead_code)]
    pub fn handle_query_change_arc(
        spotlight: &Arc<Mutex<Self>>,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        let plan_opt = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_query_change(query, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
    }

    fn prepare_query_change_inner(
        &mut self,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> (
        Vec<shell_ui::SpotlightResultItem>,
        Option<String>,
        Option<SpotlightPresentPlan>,
    ) {
        self.last_query = query.to_string();
        let (entries, calc) = compute_ranked_entries(query, runtime);
        let new_height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();

        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc.clone(), runtime);
        }

        let mut plan_opt = None;
        if self.is_open && (new_height_dip - self.last_height_dip).abs() > 0.5 {
            let target = self.resolved_active_descriptor(runtime);
            if self.hwnd != 0 {
                plan_opt = self.prepare_present_plan(
                    target,
                    new_height_dip,
                    "Spotlight resize show_spotlight_window failed",
                );
            } else {
                let placement = compute_spotlight_placement_for_monitor(
                    (SPOTLIGHT_WIDTH_DIP, new_height_dip),
                    self.shadow_margin_dip(),
                    target,
                );
                self.last_height_dip = new_height_dip;
                self.last_placement = Some(placement);
                if self.pending_open_height_dip.is_some() {
                    self.pending_open_height_dip = Some(new_height_dip);
                }
            }
        }
        (ui_items, calc, plan_opt)
    }

    #[allow(dead_code)]
    fn prepare_query_change(
        &mut self,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightPresentPlan> {
        let (ui_items, calc, plan_opt) = self.prepare_query_change_inner(query, runtime);
        runtime.spotlight_handle.update(move |state, _| {
            state.set_results(ui_items, calc);
        });
        plan_opt
    }

    /// Updates ranked results, live calculator, icons, and dynamic window height on every keystroke.
    #[allow(dead_code)]
    pub fn handle_query_change(&mut self, query: &str, runtime: &Arc<ShellRuntime>) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        if let Some(plan) = self.prepare_query_change(query, runtime) {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, false);
        }
    }

    /// Resolves a Spotlight result `id` from `current_entries`, falling back to live Dock windows,
    /// built-in commands, indexed shortcuts/UWP catalog, or direct `uwp:<AUMID>` synthesis.
    pub fn resolve_entry_by_id(&self, id: &str, runtime: &ShellRuntime) -> Option<SpotlightEntry> {
        if let Some(found) = self.current_entries.iter().find(|e| e.id == id).cloned() {
            return Some(found);
        }
        if let Some(raw_hex) = id.strip_prefix("win:") {
            let trimmed = raw_hex.trim();
            let hex = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if let Ok(hwnd) = isize::from_str_radix(hex, 16) {
                let dock_apps = runtime
                    .dock_entries
                    .read()
                    .unwrap_or_else(|e| e.into_inner());
                for app in dock_apps.iter() {
                    let has_hwnd = app.hwnds.contains(&hwnd)
                        || app.windows.iter().any(|w| w.hwnd == hwnd);
                    if has_hwnd {
                        let win_title = app
                            .windows
                            .iter()
                            .find(|w| w.hwnd == hwnd)
                            .map(|w| w.title.clone())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| app.title.clone());
                        return Some(SpotlightEntry {
                            id: id.to_string(),
                            title: win_title,
                            subtitle: app.title.clone(),
                            kind: SpotlightItemKind::OpenWindow,
                            category: AppCategory::Utilities,
                            launch_path: app.launch_path.clone().or_else(|| app.exe_path.clone()),
                            hwnd: Some(hwnd),
                            command_id: None,
                            icon_path: app.exe_path.clone(),
                            aumid: None,
                        });
                    }
                }
            }
        }
        if id.starts_with("cmd:")
            && let Some(cmd) = builtin_commands_localized(runtime.is_zh())
                .into_iter()
                .find(|c| c.id == id)
        {
            return Some(cmd);
        }
        if let Some(ref idx) = runtime.spotlight_indexer {
            let apps_snap = idx.list_apps_snapshot();
            if let Some(found) = apps_snap.iter().find(|e| e.id == id).cloned() {
                return Some(found);
            }
            let merged = runtime.merged_launcher_catalog(apps_snap);
            if let Some(found) = merged.into_iter().find(|e| e.id == id) {
                return Some(found);
            }
        } else {
            let merged = runtime.merged_launcher_catalog(Vec::new());
            if let Some(found) = merged.into_iter().find(|e| e.id == id) {
                return Some(found);
            }
        }
        if let Some(aumid) = id
            .strip_prefix("uwp:")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(SpotlightEntry {
                id: id.to_string(),
                title: aumid.to_string(),
                subtitle: String::new(),
                kind: SpotlightItemKind::Application,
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

    /// Activates the selected Spotlight result by `id`, closes Spotlight, and returns the entry.
    #[allow(dead_code)]
    pub fn handle_activate_result(
        &mut self,
        id: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightEntry> {
        let entry = self.resolve_entry_by_id(id, runtime);
        self.close(runtime);
        entry
    }
}

/// Builds [`SpotlightCallbacks`] connected to [`SpotlightController`].
pub fn build_spotlight_callbacks(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> SpotlightCallbacks {
    let rt_q = Arc::clone(&runtime);
    let sp_q = Arc::clone(&spotlight);
    let on_query_change_sync = Arc::new(move |query: &str| {
        SpotlightController::handle_query_change_sync_arc(&sp_q, query, &rt_q)
    });

    let rt_act = Arc::clone(&runtime);
    let pop_act = Arc::clone(&popovers);
    let sp_act = Arc::clone(&spotlight);
    let on_activate_result = Arc::new(move |id: &str| {
        let entry_opt = sp_act
            .lock()
            .ok()
            .and_then(|ctrl| ctrl.resolve_entry_by_id(id, &rt_act));
        allow_set_foreground_window_any();
        SpotlightController::close_arc(&sp_act, &rt_act);
        if let Some(entry) = entry_opt {
            dispatch_activated_spotlight_entry(entry, &rt_act, &pop_act, &sp_act);
        } else {
            let msg = format!("Spotlight on_activate_result unresolved id='{id}'");
            log_warn(&msg);
            eprintln!("[shell-app] {msg}");
        }
    });

    let rt_calc = Arc::clone(&runtime);
    let sp_calc = Arc::clone(&spotlight);
    let on_copy_calculator = Arc::new(move |value: &str| {
        SpotlightController::close_arc(&sp_calc, &rt_calc);
        if let Err(err) = copy_text_to_clipboard(value) {
            eprintln!("[shell-app] copy_text_to_clipboard failed: {err}");
        }
    });

    let rt_dismiss = Arc::clone(&runtime);
    let sp_dismiss = Arc::clone(&spotlight);
    let on_dismiss = Arc::new(move || {
        SpotlightController::close_arc(&sp_dismiss, &rt_dismiss);
    });

    SpotlightCallbacks {
        on_query_change: None,
        on_query_change_sync: Some(on_query_change_sync),
        on_activate_result: Some(on_activate_result),
        on_copy_calculator: Some(on_copy_calculator),
        on_dismiss: Some(on_dismiss),
    }
}

fn dispatch_activated_spotlight_entry(
    entry: SpotlightEntry,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    match entry.kind {
        SpotlightItemKind::Calculator => {
            if let Some(val) = entry.command_id {
                let _ = copy_text_to_clipboard(&val);
            }
        }
        SpotlightItemKind::OpenWindow => {
            if let Some(hwnd) = entry.hwnd {
                let fallback_path = entry.launch_path.clone();
                let fallback_aumid = entry.aumid.clone();
                let spawn_res = thread::Builder::new()
                    .name("shell-spotlight-focus".into())
                    .spawn(move || {
                        if let Err(err) = restore_or_reopen_hwnd(hwnd, fallback_path.as_deref()) {
                            let msg = format!(
                                "Spotlight restore_or_reopen_hwnd(0x{hwnd:x}) failed: {err}"
                            );
                            log_warn(&msg);
                            eprintln!("[shell-app] {msg}");
                            if fallback_aumid.is_some() {
                                launch_app_entry_async(
                                    "Spotlight-OpenWindow",
                                    None,
                                    fallback_aumid,
                                );
                            }
                        }
                    });
                if let Err(err) = spawn_res {
                    let msg = format!("Spotlight spawn shell-spotlight-focus failed: {err}");
                    log_warn(&msg);
                    eprintln!("[shell-app] {msg}");
                }
            }
        }
        SpotlightItemKind::Application => {
            let shift_held = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
            let target = crate::os_services::AppTargetSpec {
                app_id: entry.id,
                title: entry.title,
                exe_path: None,
                launch_path: entry.launch_path,
                aumid: entry.aumid,
                ..Default::default()
            };
            crate::os_services::activate_or_launch_from_runtime(
                "Spotlight",
                Arc::clone(runtime),
                target,
                shift_held,
                None,
            );
        }
        SpotlightItemKind::Command => {
            if let Some(cmd) = entry.command_id {
                execute_spotlight_command(&cmd, runtime, popovers, spotlight);
            }
        }
    }
}

fn compute_ranked_entries(
    query: &str,
    runtime: &Arc<ShellRuntime>,
) -> (Vec<SpotlightEntry>, Option<String>) {
    runtime.ensure_uwp_discovery_started();
    let calc = evaluate_calculator(query);
    let is_zh = runtime.is_zh();
    let mut entries: Vec<SpotlightEntry> = if let Some(ref indexer) = runtime.spotlight_indexer {
        indexer.ensure_scan_started();
        let dock_apps = runtime
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        // Exclude SpotlightItemKind::Calculator from the list rows because SpotlightView renders
        // its dedicated calculator result banner above the results list.
        indexer
            .search_with_dock_apps_localized(
                query,
                &dock_apps,
                SPOTLIGHT_MAX_VISIBLE_RESULTS + 1,
                is_zh,
            )
            .into_iter()
            .filter(|e| e.kind != SpotlightItemKind::Calculator)
            .take(SPOTLIGHT_MAX_VISIBLE_RESULTS)
            .collect()
    } else {
        Vec::new()
    };

    // Merge WinRT UWP/MSIX apps into Spotlight search results (deduplicated against `.lnk` and
    // open-window matches) whenever the user types a query or room remains in top results.
    let uwp_apps = runtime.discovered_uwp_apps_snapshot();
    if !uwp_apps.is_empty() && !query.trim().is_empty() {
        let uwp_entries = merge_shortcut_and_uwp_entries(Vec::new(), uwp_apps, is_zh);
        let uwp_ranked = filter_and_rank_apps(&uwp_entries, query, AppCategory::All, is_zh);
        for candidate in uwp_ranked {
            if entries.len() >= SPOTLIGHT_MAX_VISIBLE_RESULTS {
                break;
            }
            let cand_aumid = candidate
                .aumid
                .as_deref()
                .map(|a| a.trim().to_ascii_lowercase());
            let cand_title = candidate.title.trim().to_ascii_lowercase();
            let dup = entries.iter().any(|e| {
                let same_aumid = cand_aumid.as_ref().is_some_and(|ca| {
                    e.aumid
                        .as_deref()
                        .is_some_and(|ea| ea.trim().to_ascii_lowercase() == *ca)
                });
                let same_title = e.kind == SpotlightItemKind::Application
                    && e.title.trim().to_ascii_lowercase() == cand_title;
                same_aumid || same_title
            });
            if !dup {
                entries.push(candidate);
            }
        }
    }

    (entries, calc)
}

/// Computes the exact Spotlight card height in DIPs matching `shell_ui::compute_spotlight_height_dip`.
pub fn exact_spotlight_height_dip(has_calc: bool, result_count: usize) -> f32 {
    let mut height = SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0;
    if has_calc {
        height += 1.0 + SPOTLIGHT_CALC_ROW_HEIGHT_DIP;
    }
    let visible = result_count.min(SPOTLIGHT_MAX_VISIBLE_RESULTS);
    if visible > 0 {
        height += 1.0
            + SPOTLIGHT_LIST_PADDING_DIP * 2.0
            + visible as f32 * SPOTLIGHT_RESULT_ROW_HEIGHT_DIP
            + (visible.saturating_sub(1)) as f32 * SPOTLIGHT_RESULTS_ROW_GAP_DIP;
    }
    height
}

fn execute_spotlight_command(
    cmd_id: &str,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    match cmd_id {
        CMD_LOCK_SCREEN => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = lock_workstation() {
                    eprintln!("[shell-app] Spotlight lock_workstation failed: {err}");
                }
            });
        }
        CMD_SLEEP => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = sleep_system() {
                    eprintln!("[shell-app] Spotlight sleep_system failed: {err}");
                }
            });
        }
        CMD_EMPTY_RECYCLE_BIN => {
            let rt = Arc::clone(runtime);
            thread::spawn(move || {
                if let Err(err) = empty_recycle_bin() {
                    eprintln!("[shell-app] Spotlight empty_recycle_bin failed: {err}");
                }
                rt.refresh_recycle_bin_with_followup();
            });
        }
        CMD_SYSTEM_SETTINGS => {
            thread::spawn(|| {
                if let Err(err) = open_system_settings() {
                    eprintln!("[shell-app] Spotlight open_system_settings failed: {err}");
                }
            });
        }
        CMD_TASK_MANAGER => {
            thread::spawn(|| {
                if let Err(err) = open_task_manager() {
                    eprintln!("[shell-app] Spotlight open_task_manager failed: {err}");
                }
            });
        }
        CMD_TOGGLE_DOCK_AUTOHIDE => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        CMD_TOGGLE_LANGUAGE => {
            let next = runtime.locale().toggle();
            apply_locale_everywhere(next, runtime, popovers, spotlight);
        }
        CMD_QUIT_SHELL => {
            runtime.quit_shell();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HMON_RIGHT_PRIMARY: isize = 0x1001;
    const HMON_LEFT_SECONDARY: isize = 0x2002;
    const HMON_BOTTOM_SECONDARY: isize = 0x3003;

    fn three_monitor_topology() -> (
        MonitorTopology,
        DisplayDescriptor,
        DisplayDescriptor,
        DisplayDescriptor,
    ) {
        let right_primary =
            DisplayDescriptor::from_raw(HMON_RIGHT_PRIMARY, 0, 0, 2560, 1440, 144, true);
        let left_secondary =
            DisplayDescriptor::from_raw(HMON_LEFT_SECONDARY, -1920, 0, 0, 1080, 96, false);
        let bottom_secondary =
            DisplayDescriptor::from_raw(HMON_BOTTOM_SECONDARY, 0, 1440, 1920, 2520, 96, false);
        let topo = MonitorTopology::from_descriptors(vec![
            left_secondary,
            bottom_secondary,
            right_primary,
        ]);
        (topo, right_primary, left_secondary, bottom_secondary)
    }

    #[test]
    fn spotlight_resolves_target_monitor_and_centers_across_three_monitors_mixed_dpi() {
        let (topo, primary, left, bottom) = three_monitor_topology();
        let card_h_dip = exact_spotlight_height_dip(false, 4);
        let card_size = (SPOTLIGHT_WIDTH_DIP, card_h_dip);

        // 1. Cursor at (-800, 500) on Left Secondary [-1920, 0, 0, 1080] @ 100% DPI.
        let hit_left = resolve_spotlight_target_monitor(None, Some((-800, 500)), &topo)
            .expect("left secondary hit");
        assert_eq!(hit_left.hmonitor, left.hmonitor);
        let pl_left =
            compute_spotlight_placement_for_monitor(card_size, POPOVER_SHADOW_MARGIN_DIP, hit_left);
        assert!((pl_left.dpi_scale - 1.0).abs() < 1e-4);
        assert_eq!(pl_left.dpi, 96);
        let expected_left_win_w =
            (SPOTLIGHT_WIDTH_DIP * 1.0).round() as i32 + 2 * (POPOVER_SHADOW_MARGIN_DIP * 1.0).ceil() as i32;
        assert_eq!(pl_left.outer_rect_px.width(), expected_left_win_w);
        assert_eq!(
            pl_left.outer_rect_px.left,
            -1920 + (1920 - expected_left_win_w) / 2
        );
        assert_eq!(
            pl_left.outer_rect_px.top,
            ((1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_left.shadow_margin_px
        );
        assert!(pl_left.outer_rect_px.left >= -1920 && pl_left.outer_rect_px.right <= 0);
        assert_eq!(pl_left.inner_card_client_rect_px.left, pl_left.shadow_margin_px);
        assert_eq!(pl_left.inner_card_client_rect_px.top, pl_left.shadow_margin_px);

        // 2. Cursor at (600, 1800) on Bottom Secondary [0, 1440, 1920, 2520] @ 100% DPI.
        let hit_bottom = resolve_spotlight_target_monitor(None, Some((600, 1800)), &topo)
            .expect("bottom secondary hit");
        assert_eq!(hit_bottom.hmonitor, bottom.hmonitor);
        let pl_bottom = compute_spotlight_placement_for_monitor(
            card_size,
            POPOVER_SHADOW_MARGIN_DIP,
            hit_bottom,
        );
        assert!((pl_bottom.dpi_scale - 1.0).abs() < 1e-4);
        assert_eq!(
            pl_bottom.outer_rect_px.left,
            (1920 - expected_left_win_w) / 2
        );
        assert_eq!(
            pl_bottom.outer_rect_px.top,
            1440 + ((1080.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_bottom.shadow_margin_px
        );
        assert!(pl_bottom.outer_rect_px.top >= 1440 && pl_bottom.outer_rect_px.bottom <= 2520);
        assert_eq!(
            pl_bottom.inner_card_client_rect_px.top,
            pl_bottom.shadow_margin_px
        );

        // 3. Cursor at (1200, 700) on Right Primary [0, 0, 2560, 1440] @ 150% DPI.
        let hit_primary = resolve_spotlight_target_monitor(None, Some((1200, 700)), &topo)
            .expect("primary hit");
        assert_eq!(hit_primary.hmonitor, primary.hmonitor);
        let pl_primary = compute_spotlight_placement_for_monitor(
            card_size,
            POPOVER_SHADOW_MARGIN_DIP,
            hit_primary,
        );
        assert!((pl_primary.dpi_scale - 1.5).abs() < 1e-4);
        assert_eq!(pl_primary.dpi, 144);
        let expected_pri_win_w =
            (SPOTLIGHT_WIDTH_DIP * 1.5).round() as i32 + 2 * (POPOVER_SHADOW_MARGIN_DIP * 1.5).ceil() as i32;
        assert_eq!(pl_primary.outer_rect_px.width(), expected_pri_win_w);
        assert_eq!(
            pl_primary.outer_rect_px.left,
            (2560 - expected_pri_win_w) / 2
        );
        assert_eq!(
            pl_primary.outer_rect_px.top,
            ((1440.0 * SPOTLIGHT_TOP_RATIO).round() as i32) - pl_primary.shadow_margin_px
        );
    }

    #[test]
    fn spotlight_trigger_fsm_relocates_across_monitors_and_closes_only_on_same_monitor() {
        let (topo, primary, left, bottom) = three_monitor_topology();

        // Explicit MenuBar HMONITOR always overrides cursor position.
        let explicit_hit = resolve_spotlight_target_monitor(
            Some(bottom.hmonitor),
            Some((-800, 500)),
            &topo,
        )
        .expect("explicit menubar monitor");
        assert_eq!(explicit_hit.hmonitor, bottom.hmonitor);

        // Fallback to foreground monitor ONLY when cursor_pos is unavailable.
        let fg_hit = resolve_spotlight_target_monitor_with_fallback(
            None,
            None,
            Some(left.hmonitor),
            &topo,
        )
        .expect("foreground fallback");
        assert_eq!(fg_hit.hmonitor, left.hmonitor);

        // Open on primary -> trigger on left -> RelocateTo(left) -> trigger on left -> Close.
        assert_eq!(
            decide_spotlight_trigger_action(false, None, primary.hmonitor),
            SpotlightTriggerAction::OpenOn(primary.hmonitor)
        );
        assert_eq!(
            decide_spotlight_trigger_action(true, Some(primary.hmonitor), left.hmonitor),
            SpotlightTriggerAction::RelocateTo(left.hmonitor)
        );
        assert_eq!(
            decide_spotlight_trigger_action(true, Some(left.hmonitor), left.hmonitor),
            SpotlightTriggerAction::Close
        );
    }

    #[test]
    fn spotlight_zero_miss_query_increments_query_gen_and_resolves_fallback_entries() {
        use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState};
        use shell_win32::{PinStore, ShellSettingsStore, SpotlightIndexer};

        let pid = std::process::id();
        let base = std::env::temp_dir().join(format!("rune_sp_test_{pid}"));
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

        let preloaded = SpotlightEntry {
            id: "app:c:\\apps\\demo.exe".into(),
            title: "DemoApp".into(),
            subtitle: "Application".into(),
            kind: SpotlightItemKind::Application,
            category: AppCategory::Utilities,
            launch_path: Some(PathBuf::from(r"C:\Apps\demo.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        };
        let indexer = SpotlightIndexer::with_preloaded_apps(vec![preloaded.clone()]);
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

        let sp = Arc::new(Mutex::new(SpotlightController::new(true)));
        let gen_before = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
        let (items, calc) = SpotlightController::handle_query_change_sync_arc(&sp, "1+2", &runtime);
        let gen_after_1 = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
        assert_eq!(calc.as_deref(), Some("3"));
        assert!(items.is_empty());
        assert!(
            gen_after_1 > gen_before,
            "even a 0-miss calculator query must increment query_gen"
        );

        let (items_demo, _) =
            SpotlightController::handle_query_change_sync_arc(&sp, "demo", &runtime);
        let gen_after_2 = sp.lock().unwrap().query_gen.load(Ordering::Acquire);
        assert!(gen_after_2 > gen_after_1);
        assert_eq!(items_demo.len(), 1);
        assert_eq!(items_demo[0].id, preloaded.id);

        // Even after clearing current_entries (e.g. stale state), resolve_entry_by_id recovers
        // indexed apps, built-in commands, and `uwp:<AUMID>` entries.
        let mut ctrl = sp.lock().unwrap();
        ctrl.current_entries.clear();
        assert_eq!(
            ctrl.resolve_entry_by_id(&preloaded.id, &runtime)
                .map(|e| e.id),
            Some(preloaded.id)
        );
        assert_eq!(
            ctrl.resolve_entry_by_id("cmd:task_manager", &runtime)
                .and_then(|e| e.command_id),
            Some(CMD_TASK_MANAGER.to_string())
        );
        let uwp_entry = ctrl
            .resolve_entry_by_id("uwp:Microsoft.WindowsStore_8wekyb3d8bbwe!App", &runtime)
            .expect("synthesized uwp entry");
        assert_eq!(
            uwp_entry.aumid.as_deref(),
            Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            uwp_entry.launch_path.as_deref(),
            Some(std::path::Path::new(
                r"shell:AppsFolder\Microsoft.WindowsStore_8wekyb3d8bbwe!App"
            ))
        );

        let _ = std::fs::remove_file(pin_path);
        let _ = std::fs::remove_file(settings_path);
    }
}
