//! System tray click, double-click, and right-click forwarding callback with hover cleanup.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use shell_ui::{TrayClickCallback, TrayClickEvent};
use shell_win32::tray::{compute_tray_click_anchor_pt_phys, forward_tray_click_at_anchor};
use shell_win32::{
    ScreenRectPx, TrayClickKind, TrayIconEntry, dismiss_lingering_hover_popups_excluding,
    forward_tray_hover_leave, get_cursor_pos_px, release_thread_tray_uia,
    set_tray_hover_winevent_watch,
};

use crate::popovers::{PopoverController, PopoverMonitorContext, hard_hide_tray_tooltip_bubble};
use crate::state::ShellRuntime;

use super::popup_geometry::{lookup_stored_tray_icon_rect_px, menubar_rect_from_layout};
use super::session::{ActiveTrayHoverContext, TrayHoverSessionState};

pub(super) fn build_tray_click_callback(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> TrayClickCallback {
    Arc::new(move |tray_id: &str, ev: TrayClickEvent| {
        handle_tray_click_event(
            tray_id,
            ev,
            is_primary,
            &monitor_ctx_provider,
            &hover_session,
            &local_tray_rects,
            &runtime,
            &popovers,
        );
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_tray_click_event(
    tray_id: &str,
    ev: TrayClickEvent,
    is_primary: bool,
    monitor_ctx_provider: &Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    local_tray_rects: &Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctx = monitor_ctx_provider();
    runtime.set_active_focus_monitor(ctx.monitor_id);
    hard_hide_tray_tooltip_bubble(runtime, popovers);
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close(runtime);
    }
    runtime.broadcast_to_all_menubars_if(|state| {
        let _ = state.on_tray_mouse_button_down();
        false
    });
    let prev_hover = lock_hover_session_for_click(hover_session, tray_id);

    let entry_opt = {
        let guard = runtime
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard.iter().find(|t| t.id == tray_id).cloned()
    };
    let Some(entry) = entry_opt else {
        return;
    };

    // Clear unread blinking lock-free before spawning Win32 click forwarding so collapsed
    // auto-peeking icons retract immediately across all monitors without holding locks
    // across `SendMessageTimeoutW` / `PostMessageW`.
    let _ = runtime.notify_tray_slot_clicked(entry.runtime_key(), &entry.id);
    let layout = ctx.dock_layout;
    let menubar_rect_px = menubar_rect_from_layout(layout);
    let stored_rect =
        lookup_stored_tray_icon_rect_px(tray_id, is_primary, local_tray_rects, runtime);
    if let Some(r) = stored_rect {
        // Keep Shell_NotifyIconGetRect mirrored to the exact clicked monitor's MenuBar rect.
        runtime.update_tray_screen_rect(Some(tray_id), r);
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
    spawn_tray_click_forward_thread(
        entry,
        kind,
        click_pt_phys,
        anchor_pt_phys,
        menubar_rect_px,
        stored_rect,
        prev_hover,
    );
}

fn lock_hover_session_for_click(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    tray_id: &str,
) -> Option<(ActiveTrayHoverContext, bool, bool)> {
    let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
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
}

fn spawn_tray_click_forward_thread(
    entry: TrayIconEntry,
    kind: TrayClickKind,
    click_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    stored_rect: Option<ScreenRectPx>,
    prev_hover: Option<(ActiveTrayHoverContext, bool, bool)>,
) {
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
            if prev.entry.id != entry.id || (kind == TrayClickKind::RightClick && had_flyout) {
                dismiss_lingering_hover_popups_excluding(&prev.entry, &prev.baseline_hwnds);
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
