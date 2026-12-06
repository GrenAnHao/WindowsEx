//! WinEvent preemption background worker, live external popup evaluation, and hover popup guard
//! arming.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_win32::{
    HoverGeoContext, ScreenRectPx, WINEVENT_SYSTEM_MENUPOPUPSTART, arm_tray_hover_popup_guard,
    get_cursor_pos_px, snapshot_tray_top_level_windows, stabilize_tray_app_popups_excluding,
};

use crate::popovers::{PopoverController, hard_hide_tray_tooltip_bubble};
use crate::state::ShellRuntime;

use super::session::{ActiveTrayHoverContext, TrayHoverSessionState, TrayHoverWinEventSignal};

pub(crate) fn ensure_tray_hover_winevent_worker(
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

pub(crate) fn handle_tray_hover_winevent_signal(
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
        stabilize_and_arm_hover_guard(
            &active_ctx,
            active_ctx.menubar_rect_px,
            active_ctx.icon_rect_px,
            geo,
            signal_gen,
            hover_session,
        );
    }
}

pub(super) fn stabilize_and_arm_hover_guard(
    active: &ActiveTrayHoverContext,
    menubar_rect_px: ScreenRectPx,
    icon_rect_px: ScreenRectPx,
    geo: HoverGeoContext,
    cur_gen: u64,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
) {
    let popups = stabilize_tray_app_popups_excluding(
        &active.entry,
        Some(menubar_rect_px),
        false,
        false,
        &active.baseline_hwnds,
    );
    if popups.is_empty() {
        return;
    }
    arm_tray_hover_popup_guard(
        &active.entry,
        active.baseline_hwnds.clone(),
        popups,
        Some(menubar_rect_px),
        Some(icon_rect_px),
    );
    // Refresh detected popup rects after clamping below the top MenuBar so
    // `is_cursor_inside_active_popup_with_margin` tracks settled on-screen coordinates.
    let refreshed =
        snapshot_tray_top_level_windows(active.owner_pid, active.owner_hwnd, &active.tree_pids);
    let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
    if sess.generation == cur_gen && !sess.suppressed_by_click {
        let _ = sess.detector.evaluate(&refreshed, geo);
    }
}
