use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Cx, El, PointerPress, Tx};
use shell_compositor::{
    BackdropRegion, InteractiveHitRegions, RectPx, ensure_shell_overlay_topmost,
    sample_cursor_client_dip,
};
use shell_ui::{DockBoundsDip, DockState, dock_poll, dock_poll_with_cursor, dock_view};

use crate::startup_metrics;
use crate::state::{ShellRuntime, is_dock_popover_open_global, is_remote_rdp_session_global};

use super::reposition::{
    DOCK_BLANK_RCLICK_SLOT, DOCK_ICON_DRAIN_SLOT, MULTI_MONITOR_RECONCILE_SLOT,
};

/// Lock-free VSync Dock input & hit-region bridge shared between Win32 subclassing,
/// `shell_dock_poll`, and `DockCompositorState` (zero locks per frame).
pub(crate) static DOCK_VSYNC_HWND: AtomicIsize = AtomicIsize::new(0);
pub(super) static DOCK_VSYNC_DPI_BITS: AtomicU32 = AtomicU32::new(0);
pub(super) static DOCK_VSYNC_HIDDEN: AtomicBool = AtomicBool::new(false);
pub(super) static DOCK_VSYNC_POPOVER_OPEN: AtomicBool = AtomicBool::new(false);
pub(crate) static DOCK_VSYNC_ENTER_HINT: AtomicBool = AtomicBool::new(false);
pub(crate) static DOCK_POLL_PUMPED_SINCE_ANIM_TICK: AtomicBool = AtomicBool::new(false);
pub(crate) static DOCK_VSYNC_NEEDS_HIT_SYNC: AtomicBool = AtomicBool::new(false);

pub(crate) struct DockVSyncUiHandles {
    pub(crate) pointer_dirty: Arc<AtomicBool>,
    pub(crate) dock_hovered: Arc<AtomicBool>,
    pub(crate) raw_mouse_is_absolute: Arc<AtomicBool>,
    pub(crate) hit_regions: InteractiveHitRegions,
    pub(crate) last_hit_rect_px: Option<RectPx>,
}

thread_local! {
    pub(crate) static DOCK_VSYNC_HANDLES: RefCell<Option<DockVSyncUiHandles>> = const { RefCell::new(None) };
}

#[inline]
pub(super) fn reset_dock_vsync_hit_cache() {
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
pub(super) fn compute_effective_dock_hit_rect_px(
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
/// Runs the registered STA UI-thread multi-monitor reconciliation closure if present.
/// Safe to invoke either from `shell_dock_poll` or from a `menubar_handle.update(...)`
/// wakeup when the primary Dock is currently hidden.
pub(crate) fn run_registered_multi_monitor_reconcile() {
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

pub(crate) fn shell_dock_poll(s: &mut DockState, now: f64, tx: &mut Tx) -> bool {
    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
    DOCK_POLL_PUMPED_SINCE_ANIM_TICK.store(true, Ordering::Release);
    if startup_metrics::global().is_dock_frame0_presented() {
        run_registered_multi_monitor_reconcile();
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
    let (was_dirty, win32_hovered, raw_abs) = DOCK_VSYNC_HANDLES.with(|cell| {
        if let Some(h) = cell.borrow().as_ref() {
            (
                h.pointer_dirty.swap(false, Ordering::AcqRel),
                h.dock_hovered.load(Ordering::Acquire),
                h.raw_mouse_is_absolute.load(Ordering::Acquire),
            )
        } else {
            (false, false, false)
        }
    });

    s.set_remote_hover_smoothing(is_remote_rdp_session_global() || raw_abs);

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

    let dock_popover_open = is_dock_popover_open_global();
    let tooltip_suppressed_changed = s.set_tooltip_suppressed_by_popover(dock_popover_open);
    let needs_rebuild = dock_poll_with_cursor(s, cursor_dip, now, tx);
    DOCK_VSYNC_NEEDS_HIT_SYNC.store(
        s.has_active_presence_transitions() || s.has_active_drag_slide(),
        Ordering::Release,
    );
    if tooltip_suppressed_changed && !needs_rebuild {
        tx.live_only();
    }

    if !hidden {
        let pill_bounds = s.current_animated_bounds();
        let hit_rect_dip = s.current_pill_hit_rect();
        let hit_popover_open =
            dock_popover_open || DOCK_VSYNC_POPOVER_OPEN.load(Ordering::Acquire);
        let hit_px =
            compute_effective_dock_hit_rect_px(pill_bounds, hit_rect_dip, hit_popover_open, scale);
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
