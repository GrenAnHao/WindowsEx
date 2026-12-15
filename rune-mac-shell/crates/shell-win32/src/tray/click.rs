//! System tray click forwarding, hover forwarding, protocol packing, callback verification, and
//! on-demand re-registration, split by responsibility.
//!
//! - [`protocol`]: dual v4/legacy parameter packing, event sequences, anchor & cursor geometry.
//! - [`callbacks`]: verified callback/version tables, rect-query/forwarded maps, UIPI probe.
//! - [`reregister`]: on-demand `TaskbarCreated` re-registration and persisted useless-exe cache.
//! - [`hover`]: hover owner context and `WM_MOUSEMOVE` / `NIN_POPUPOPEN` / `NIN_POPUPCLOSE`.
//! - [`wake`]: main-window restoration, bottom-popup relocation, and silent wake clicks.
//! - [`resolve`]: live owner HWND, PID, callback, and `uVersion` resolution before clicking.
//! - [`forward`]: anchored click forwarding (`forward_tray_click*`) and escalation.

mod callbacks;
mod forward;
mod hover;
mod protocol;
mod reregister;
mod resolve;
mod wake;

pub use protocol::{
    compute_tray_anchor_pt_phys, compute_tray_click_anchor_pt_phys,
    normalize_tray_protocol_version, pack_tray_click_messages,
    pack_tray_click_messages_with_anchor, pack_tray_params, pinned_cursor_pos_for_tray_click,
    tray_click_event_sequence, tray_effective_callback_message, tray_icon_center_pt_phys,
    tray_uses_v3_protocol, tray_uses_v4_protocol,
};
pub(in crate::tray) use protocol::{
    lookup_recent_click_anchor_rect, make_dword, register_active_tray_screen_rects,
    synthesize_click_anchor_rect,
};

pub(in crate::tray) use callbacks::{
    PROXY_NOTIFY_SEQ, activate_custom_tray_popup, attach_version_to_verified_callback,
    is_hwnd_token_alive, lookup_forwarded_tray_target, prune_verified_tray_callbacks,
    record_learned_rect_query_owner, record_verified_tray_callback, tray_owner_thread_in_menu_mode,
};
#[cfg(test)]
pub(in crate::tray) use callbacks::{
    lookup_learned_rect_query_owner, lookup_verified_tray_callback, verified_tray_callbacks,
};

pub use reregister::{
    TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS, TRAY_ONDEMAND_REREGISTER_WAIT_MS,
    request_tray_apps_reregister_via_proxy,
};
pub(in crate::tray) use reregister::{
    forget_tray_reregister_useless, tray_app_data_dir, tray_reregister_known_useless,
    write_tray_app_data_file_atomic,
};
#[cfg(test)]
pub(in crate::tray) use reregister::{
    TEST_APP_DATA_DIR, mark_tray_reregister_useless, reset_persisted_tray_caches_for_test,
};

pub use hover::{
    TrayHoverOwnerContext, can_receive_tray_hover, forward_tray_hover, forward_tray_hover_leave,
    forward_tray_hover_move, forward_tray_hover_move_immediate, forward_tray_hover_open,
    resolve_tray_hover_owner_context,
};
#[cfg(test)]
pub(in crate::tray) use hover::should_throttle_tray_hover;

pub use wake::send_tray_wake_click;
#[cfg(test)]
pub(in crate::tray) use wake::should_probe_v4_wake;

pub use forward::{
    forward_tray_click, forward_tray_click_at, forward_tray_click_at_anchor,
    forward_tray_click_with_anchor,
};
