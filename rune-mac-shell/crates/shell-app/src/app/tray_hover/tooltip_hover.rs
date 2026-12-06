//! System tray hover tooltip dwell callback and live custom-flyout pre-show preemption.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use shell_ui::TrayHoverCallback;
use shell_win32::tray::compute_tray_anchor_pt_phys;
use shell_win32::{
    ExternalTrayPopupDetector, HoverGeoContext, ScreenRectPx, get_cursor_pos_px,
    resolve_tray_hover_owner_context, snapshot_tray_top_level_windows,
};

use crate::popovers::{
    PopoverController, PopoverMonitorContext, cursor_within_tray_icon,
    hard_hide_tray_tooltip_bubble, hide_tray_tooltip_bubble, show_tray_tooltip_bubble_on_monitor,
};
use crate::state::ShellRuntime;

use super::popup_geometry::{menubar_rect_from_layout, resolve_tray_icon_rect_px};
use super::session::{ActiveTrayHoverContext, TrayHoverSessionState};
use super::winevent_worker::stabilize_and_arm_hover_guard;

enum PreCheck {
    Suppressed { known_id: Option<String> },
    EvaluateLive { cur_gen: u64, active: Box<ActiveTrayHoverContext> },
    EvaluateFallback,
}

pub(super) fn build_tray_hover_callback(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> TrayHoverCallback {
    Arc::new(move |hover_ev: Option<(&str, &str, f32)>| match hover_ev {
        Some((tray_id, tooltip, anchor_x_dip)) => {
            handle_tray_hover_enter(
                tray_id,
                tooltip,
                anchor_x_dip,
                is_primary,
                &monitor_ctx_provider,
                &hover_session,
                &local_tray_rects,
                &runtime,
                &popovers,
            );
        }
        None => {
            hide_tray_tooltip_bubble(&runtime, &popovers);
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_tray_hover_enter(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    is_primary: bool,
    monitor_ctx_provider: &Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    local_tray_rects: &Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctx = monitor_ctx_provider();
    let layout = ctx.dock_layout;
    let scale = layout.scale.max(0.5) as f32;
    let pt_opt = get_cursor_pos_px();
    if let Some(pt) = pt_opt
        && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
    {
        hard_hide_tray_tooltip_bubble(runtime, popovers);
        return;
    }
    let menubar_rect_px = menubar_rect_from_layout(layout);
    let icon_rect_px = resolve_tray_icon_rect_px(
        tray_id,
        anchor_x_dip,
        is_primary,
        layout,
        scale,
        menubar_rect_px,
        local_tray_rects,
        runtime,
    );
    let cursor_px =
        pt_opt.unwrap_or_else(|| compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px)));

    // `TrayTooltipFsm` in `shell-ui` already drove `550 ms / 480 ms / 750 ms`.
    // Perform a live pre-show custom-popup check without stacking any secondary sleep!
    let pre_check = classify_tray_hover_precheck(hover_session, tray_id);
    let allowed = match pre_check {
        PreCheck::Suppressed { known_id } => {
            suppress_tray_tooltip_hover_ui(runtime, popovers, known_id);
            false
        }
        PreCheck::EvaluateLive { cur_gen, active } => !evaluate_live_hover_popup(
            cur_gen,
            active,
            icon_rect_px,
            cursor_px,
            menubar_rect_px,
            scale,
            hover_session,
            runtime,
            popovers,
        ),
        PreCheck::EvaluateFallback => !evaluate_fallback_hover_popup(
            tray_id,
            icon_rect_px,
            cursor_px,
            menubar_rect_px,
            scale,
            runtime,
            popovers,
        ),
    };
    if !allowed {
        return;
    }

    let live_tooltip = runtime
        .tray_entries
        .read()
        .ok()
        .and_then(|guard| {
            guard
                .iter()
                .find(|t| t.id == tray_id)
                .map(|t| t.tooltip.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| tooltip.to_string());

    show_tray_tooltip_bubble_on_monitor(
        tray_id,
        &live_tooltip,
        anchor_x_dip,
        Some(ctx),
        runtime,
        popovers,
    );
}

fn classify_tray_hover_precheck(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    tray_id: &str,
) -> PreCheck {
    let mut sess_guard = hover_session.lock().unwrap_or_else(|e| e.into_inner());
    let sess = &mut *sess_guard;
    let Some(ref active) = sess.active else {
        return PreCheck::EvaluateFallback;
    };
    if active.entry.id != tray_id {
        return PreCheck::EvaluateFallback;
    }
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
    } else if active.baseline_ready && (active.owner_pid != 0 || active.owner_hwnd != 0) {
        PreCheck::EvaluateLive {
            cur_gen: sess.generation,
            active: Box::new(active.clone()),
        }
    } else {
        PreCheck::EvaluateFallback
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_live_hover_popup(
    cur_gen: u64,
    active: Box<ActiveTrayHoverContext>,
    icon_rect_px: ScreenRectPx,
    cursor_px: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    scale: f32,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) -> bool {
    let current_windows =
        snapshot_tray_top_level_windows(active.owner_pid, active.owner_hwnd, &active.tree_pids);
    let geo = HoverGeoContext {
        icon_rect_px,
        cursor_px,
        menubar_rect_px,
        dpi_scale: scale,
    };
    let (blocked, known_id, should_arm_guard) = {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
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
    if !blocked {
        return false;
    }
    suppress_tray_tooltip_hover_ui(runtime, popovers, known_id);
    if should_arm_guard {
        let sess_arm = Arc::clone(hover_session);
        thread::spawn(move || {
            stabilize_and_arm_hover_guard(
                &active,
                menubar_rect_px,
                icon_rect_px,
                geo,
                cur_gen,
                &sess_arm,
            );
        });
    }
    true
}

fn evaluate_fallback_hover_popup(
    tray_id: &str,
    icon_rect_px: ScreenRectPx,
    cursor_px: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    scale: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) -> bool {
    // Fallback when `on_tray_pointer_move` did not run for `tray_id` (or its
    // baseline is not yet ready): inspect live top-level windows with a temporary
    // `ExternalTrayPopupDetector` to catch Condition C custom flyouts / `#32768`
    // menus below the MenuBar without inheriting another icon's suppression lock.
    let entry_opt = {
        let guard = runtime
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.iter().find(|t| t.id == tray_id).cloned()
    };
    let Some(entry) = entry_opt else {
        return false;
    };
    let owner_ctx = resolve_tray_hover_owner_context(&entry);
    let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
    let owner_hwnd = owner_ctx.as_ref().map_or(entry.hwnd, |c| c.owner_hwnd);
    let tree_pids = owner_ctx
        .as_ref()
        .map(|c| c.tree_pids.clone())
        .unwrap_or_default();
    let current_windows = snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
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
        suppress_tray_tooltip_hover_ui(runtime, popovers, None);
        return true;
    }
    false
}

fn suppress_tray_tooltip_hover_ui(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
    known_id: Option<String>,
) {
    hard_hide_tray_tooltip_bubble(runtime, popovers);
    runtime.broadcast_to_all_menubars(move |state| {
        let _ = state.suppress_current_tray_tooltip_hover();
        if let Some(ref id) = known_id {
            state.mark_known_custom_flyout_id(id.clone(), true);
        }
    });
}
