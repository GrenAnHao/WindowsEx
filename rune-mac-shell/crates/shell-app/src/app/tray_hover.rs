//! Live MenuBar callback wiring, system-tray hover/click handoff, external flyout detection,
//! and WinEvent preemption worker.

mod menubar_callbacks;
mod pointer_move;
mod popup_geometry;
mod session;
mod tooltip_hover;
mod tray_click;
mod winevent_worker;

pub(crate) use self::menubar_callbacks::build_live_menubar_callbacks;
#[allow(unused_imports)]
pub(crate) use self::popup_geometry::{
    is_cursor_inside_tray_popup_below_menubar, resolve_tray_icon_rect_px,
};
#[allow(unused_imports)]
pub(crate) use self::session::{
    ActiveTrayHoverContext, TrayHoverSessionState, TrayHoverWinEventSignal,
    lock_tray_hover_on_mouse_down,
};
#[allow(unused_imports)]
pub(crate) use self::winevent_worker::{
    ensure_tray_hover_winevent_worker, handle_tray_hover_winevent_signal,
};
