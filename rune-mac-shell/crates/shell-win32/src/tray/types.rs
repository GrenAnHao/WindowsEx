//! Shared tray data types, constants, and pure helpers, split by responsibility. Every name keeps
//! its original `super::types::…` path through the re-exports below.
//!
//! - [`constants`]: COM GUIDs, timer IDs, `WM_` messages, poll cadences, protocol flags, and the
//!   timing atomics (`TaskbarCreated` grace, self-write debounce).
//! - [`entry`]: public runtime data types ([`TrayIconEntry`], proxy mode, click kinds/outcomes).
//! - [`diagnostics`]: `--list-tray` diagnostics (filter reason, outcome, identity, containers).
//! - [`merge`]: registry/raw/merged records and the pure 3-container merger.
//! - [`path_resolve`]: KnownFolder GUID parsing and `ExecutablePath` resolution.
//! - [`explorer_allowlist`]: Bluetooth / Safely Remove Hardware re-surfacing and fallbacks.
//! - [`wic_codec`]: WIC `IconSnapshot` PNG decode / encode.

mod constants;
mod diagnostics;
mod entry;
mod explorer_allowlist;
mod merge;
mod path_resolve;
mod wic_codec;

pub use constants::{
    AWT_TRAY_CALLBACK_MSG, BLANK_FRAME_HASH, CHROMIUM_TRAY_CALLBACK_MSG, CLSID_TRAY_NOTIFY,
    ELECTRON_TRAY_CALLBACK_MSG, IID_INOTIFICATION_CB, IID_ITRAY_NOTIFY_LEGACY,
    IID_ITRAY_NOTIFY_WIN8PLUS, NIN_POPUPCLOSE, NIN_POPUPOPEN, NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3,
    QT_TRAY_CALLBACK_MSG, SCITER_TRAY_CALLBACK_MSG, TAO_TRAY_CALLBACK_MSG,
    TRAY_BLINK_IDLE_CLEAR_MS, TRAY_BLINK_RECHECK_MS, TRAY_BLINK_WINDOW_MS, TRAY_GHOST_HOLD_MS,
    TRAY_ICON_VISIBLE_ALPHA_THRESHOLD, TRAY_LAYOUT_SCHEMA_VERSION, TRAY_POLL_INTERVAL_MS,
    WINFORMS_TRAY_CALLBACK_MSG, WU_TRAY_CALLBACK_MSG, explorer_tray_is_rendering,
};
pub(in crate::tray) use constants::{
    COPYDATA_APPBAR, COPYDATA_TRAY_GET_RECT, COPYDATA_TRAY_NOTIFY, DEFAULT_TRAY_CALLBACK_MSG,
    EXPLORER_SYNC_PROBE_STRIDE, EXPLORER_UIA_ONLY_PROBE_STRIDE, IID_IUNKNOWN,
    LAST_SELF_REGISTRY_WRITE_MS, MAX_TOOLBAR_BUTTONS, NIF_GUID_FLAG, NIF_ICON_FLAG,
    NIF_MESSAGE_FLAG, NIF_STATE_FLAG, NIF_TIP_FLAG, PNG_MAGIC, PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD,
    SELF_REGISTRY_WRITE_DEBOUNCE_MS, SHELL_TRAY_DATA_SIGNATURE, TRAY_HEAVY_LIVENESS_INTERVAL_MS,
    TRAY_HOVER_THROTTLE_MS, TRAY_PROXY_TOPMOST_INTERVAL_MS, TRAY_PROXY_TOPMOST_TIMER_ID,
    TRAY_REFRESH_TIMER_ID, TRAY_TAP_ACTIVE_FAST_POLL_MS, TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS,
    WM_TRAY_APPLY_LOCAL_LAYOUT, WM_TRAY_CHECK_LIVENESS, WM_TRAY_CLEAR_BLINKING,
    WM_TRAY_DRAIN_PROXY, WM_TRAY_DRAIN_TAP, WM_TRAY_FORCE_REFRESH, WM_TRAY_OWNER_DESTROYED,
    WM_TRAY_POPUP_ESCAPE, WM_TRAY_POPUP_OUTSIDE_CLICK, WM_TRAY_POPUP_WINEVENT,
    WM_TRAY_PROCESS_EXITED, WM_TRAY_SET_PROXY_ACTIVE, mark_self_registry_write_now, mark_taskbar_created_broadcast_now,
    monotonic_ms_now, remaining_self_write_debounce_ms, within_taskbar_created_grace,
};

pub use entry::{
    ShellTrayBalloonEvent, TrayBalloonCallback, TrayClickKind, TrayClickOutcome, TrayIconEntry,
    TrayPackedMessage, TrayProxyMode, TrayRuntimeKey, TrayScreenRectMap,
};

pub use diagnostics::{
    TBSTATE_HIDDEN_FLAG, TRAY_CLASS_IDENTITY_PREFIX, TrayButtonDiag, TrayButtonOutcome,
    TrayFilterReason, TrayIdentityKind, TrayMergeReport, TrayToolbarContainer,
    TrayToolbarContainerDiag, TrayToolbarScanDiag, is_class_identity,
};

pub use merge::{
    MergedToolbarTrayItem, NotifyIconRegRecord, RawToolbarTrayItem, default_is_promoted_for_source,
    merge_toolbar_tray_items, merge_toolbar_tray_items_with_report,
};
pub(in crate::tray) use merge::{
    find_matching_reg_record, normalized_exe_key_from_str, normalized_guid_string,
};

pub use path_resolve::{parse_guid_str, resolve_notify_icon_exe_path};
pub(in crate::tray) use path_resolve::is_self_shell_exe;

pub(in crate::tray) use explorer_allowlist::{
    ExplorerAllowlistedTrayGuid, classify_explorer_allowlisted_guid,
    default_tooltip_for_explorer_guid_locale, find_bluetooth_notification_area_hwnd,
    is_bluetooth_notification_area_enabled, open_explorer_allowlisted_fallback,
};
// Consumed only by the tray test module via `super::types::…`.
#[cfg(test)]
pub(in crate::tray) use explorer_allowlist::{
    EXPLORER_BLUETOOTH_TRAY_GUID, EXPLORER_SAFELY_REMOVE_HARDWARE_GUID,
    default_tooltip_for_explorer_guid, explorer_allowlisted_fallback_target,
    is_bluetooth_notification_area_enabled_value,
};

pub use wic_codec::{decode_png_bytes_wic, encode_rgba_png_wic};
pub(crate) use wic_codec::decode_image_bytes_wic;
pub(in crate::tray) use wic_codec::fnv1a_hash_bytes;
