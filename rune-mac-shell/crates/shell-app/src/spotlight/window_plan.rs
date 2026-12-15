// Out-of-lock Win32 present and hide execution plans for the Spotlight HWND.

use std::sync::Arc;

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, HostBackdropController, MAX_SAFE_WINDOW_EXTENT_PX, PendingDpiSlot,
    RepositionGuard, get_hwnd_dpi_scale, get_window_rect_px, hide_overlay_window,
    notify_window_geometry_sync, reposition_window_px_atomic, show_spotlight_window,
    show_spotlight_window_with_margin,
};
use shell_ui::SPOTLIGHT_CORNER_RADIUS_DIP;

use super::placement::SpotlightPlacementPx;
/// Out-of-lock execution plan for atomic Win32 positioning, DPI synchronization, and
/// `HostBackdropController` presentation.
pub(super) struct SpotlightPresentPlan {
    pub(super) hwnd: isize,
    pub(super) window_handle: Option<WindowHandle>,
    pub(super) pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    pub(super) placement: SpotlightPlacementPx,
    pub(super) release_on_close: bool,
    pub(super) reduce_transparency: bool,
    pub(super) desired_backdrop_style: Option<BackdropStyle>,
    pub(super) backdrop: Option<HostBackdropController>,
    pub(super) err_ctx: &'static str,
}

/// Out-of-lock execution plan for hiding an open Spotlight HWND without holding `SpotlightController`.
pub(super) struct SpotlightHidePlan {
    pub(super) hwnd: isize,
    pub(super) backdrop: Option<HostBackdropController>,
}

pub(super) fn execute_present_plan(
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
                if let (Some(bd), Some(style)) =
                    (plan.backdrop.as_mut(), plan.desired_backdrop_style)
                {
                    let _ = bd.set_style(style);
                }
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
                if let (Some(bd), Some(style)) =
                    (plan.backdrop.as_mut(), plan.desired_backdrop_style)
                {
                    let _ = bd.set_style(style);
                }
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

pub(super) fn execute_hide_plan(mut plan: SpotlightHidePlan) -> (isize, Option<HostBackdropController>) {
    if plan.hwnd != 0
        && let Err(err) = hide_overlay_window(plan.hwnd, plan.backdrop.as_mut())
    {
        eprintln!("[shell-app] Spotlight hide_overlay_window failed: {err}");
    }
    (plan.hwnd, plan.backdrop)
}
