//! Tier 0a transparent `Shell_TrayWnd` `WM_COPYDATA` proxy, wire parsers, dedicated message-loop
//! thread, and targeted `TaskbarCreated` broadcast, split by responsibility.
//!
//! - [`wire`]: `SHELLTRAYDATA` / `Shell_NotifyIconGetRect` wire parsers and rect lookups.
//! - [`events`]: pending proxy event queue, commit publishing, and tray-list diagnostics.
//! - [`wnd_proc`]: `WM_COPYDATA` forwarding, reply fixups, and `tray_proxy_wnd_proc`.
//! - [`window`]: proxy window creation, `GWLP_USERDATA` lifetime, and [`TrayProxyThread`].
//! - [`broadcast`]: targeted `EnumWindows` + `HWND_MESSAGE` `TaskbarCreated` broadcast.

mod broadcast;
mod events;
mod window;
mod wire;
mod wnd_proc;

pub(crate) use broadcast::broadcast_taskbar_created;
pub(in crate::tray) use broadcast::broadcast_taskbar_created_and_rehide_shell;
#[cfg(test)]
pub(in crate::tray) use broadcast::{
    rehide_taskbars_after_proxy_broadcast_with, should_skip_taskbar_created_target,
};

pub(crate) use events::describe_tray_list;
pub(in crate::tray) use events::{
    PendingProxyEvent, drain_pending_proxy_events, last_committed_tray_entries,
};
#[cfg(test)]
pub(in crate::tray) use events::TrayProxyWindowData;

pub(crate) use window::{
    emergency_destroy_tray_proxy, has_active_tray_proxy, promote_active_tray_proxy_zorder,
    reassert_tray_proxy_topmost, should_enable_tray_proxy,
};
pub(in crate::tray) use window::{ACTIVE_PROXY_TRAY_HWND, TrayProxyThread};
#[cfg(test)]
pub(in crate::tray) use window::{
    borrow_tray_proxy_data, destroy_tray_proxy_hwnd, store_tray_proxy_data,
};

pub(crate) use wire::{
    ParsedNotifyIconRectQuery, ParsedShellTrayEvent, parse_notify_icon_rect_query,
    parse_shell_tray_copydata,
};
pub(in crate::tray) use wire::{is_excluded_proxy_exe, resolve_exe_path_for_hwnd};
#[cfg(test)]
pub(in crate::tray) use wire::{
    explorer_copydata_timeout_ms, explorer_tray_notify_timeout_ms, lookup_proxy_screen_rect,
};

#[cfg(test)]
pub(in crate::tray) use wnd_proc::tray_proxy_wnd_proc;
