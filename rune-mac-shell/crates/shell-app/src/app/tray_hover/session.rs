//! Shared tray hover session state types and mouse-down lockout handler.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use shell_win32::{
    ExternalTrayPopupDetector, ScreenRectPx, TrayIconEntry, TrayStableKey,
    set_tray_hover_winevent_watch,
};

use crate::popovers::{PopoverController, hard_hide_tray_tooltip_bubble};
use crate::state::ShellRuntime;

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrayHoverWinEventSignal {
    pub(crate) generation: u64,
    pub(crate) event: u32,
}

#[derive(Clone)]
pub(crate) struct ActiveTrayHoverContext {
    pub(crate) entry: TrayIconEntry,
    pub(crate) stable_key: TrayStableKey,
    pub(crate) owner_pid: u32,
    pub(crate) owner_hwnd: isize,
    pub(crate) tree_pids: HashSet<u32>,
    pub(crate) supports_nin_popup: bool,
    pub(crate) baseline_hwnds: HashSet<isize>,
    pub(crate) baseline_ready: bool,
    pub(crate) menubar_rect_px: ScreenRectPx,
    pub(crate) icon_rect_px: ScreenRectPx,
    pub(crate) dpi_scale: f32,
    pub(crate) anchor_x_dip: f32,
    pub(crate) anchor_pt_phys: (i32, i32),
}

#[derive(Default)]
pub(crate) struct TrayHoverSessionState {
    pub(crate) active: Option<ActiveTrayHoverContext>,
    pub(crate) generation: u64,
    pub(crate) detector: ExternalTrayPopupDetector,
    pub(crate) suppressed_for_current_hover: bool,
    pub(crate) suppressed_by_click: bool,
    pub(crate) hover_open_sent: bool,
    pub(crate) hover_guard_armed: bool,
    pub(crate) leaving: bool,
    pub(crate) winevent_tx: Option<std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>>,
}

pub(super) fn clear_active_hover_session(sess: &mut TrayHoverSessionState) {
    sess.active = None;
    sess.leaving = false;
    sess.suppressed_for_current_hover = false;
    sess.suppressed_by_click = false;
    sess.hover_open_sent = false;
    sess.hover_guard_armed = false;
    sess.detector.end_hover();
    set_tray_hover_winevent_watch(0, 0, None);
}

/// Immediately locks the active tray hover cycle on any MenuBar mouse button down
/// (`WM_LBUTTONDOWN` / `WM_LBUTTONDBLCLK` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN`), marks the
/// detector clicked (so click-opened menus never pollute `known_custom_flyout_icons`), syncs
/// `MenuBarState::on_tray_mouse_button_down()`, and `0 ms` hard-hides any visible tray tooltip.
pub(crate) fn lock_tray_hover_on_mouse_down(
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
