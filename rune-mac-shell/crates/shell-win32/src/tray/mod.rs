//! Multi-tier live Windows System Tray (`Shell_NotifyIcon`) engine for Windows 10 & Windows 11
//! (including Win11 22H2–25H2 build 26100+ where `CLSID_TrayNotify` `LocalServer32` and `ToolbarWindow32`
//! were removed in favor of the XAML tray + `HKCU\Control Panel\NotifyIconSettings`).
//!
//! Architecture:
//! 1. **Tier 0 (`ITrayNotify` COM + `ToolbarWindow32`, Win10 / Win11 < 26100):** Instantiates
//!    `CLSID_TrayNotify` (`{25DEAD04-1EAC-4911-9E3A-AD0A4AB560FD}`, `CLSCTX_LOCAL_SERVER`) on a
//!    dedicated STA thread and supplements/falls back to **every** `ToolbarWindow32` descendant of
//!    `Shell_TrayWnd` / `NotifyIconOverflowWindow` (`EnumChildWindows`, any nesting depth). Visibility
//!    is decided per button by `classify_toolbar_tray_button`: only `TRAYDATA.dw_state & NIS_HIDDEN`
//!    (the app hid its own icon), empty placeholder slots (`hIcon == 0 && TBSTATE_HIDDEN`), dead HWNDs
//!    and Explorer-internal system placeholders are dropped — a `TBSTATE_HIDDEN` flag on a third-party
//!    button is **never** a drop criterion (Win11 XAML hosts flag live promoted / overflow buttons
//!    hidden while `Shell_TrayWnd` is hidden). Runtime dedup is keyed on the low-32-bit normalized
//!    `(hwnd, uID)`, never on `(exe_path, uID)` (empty paths of elevated siblings collide); owners are
//!    resolved with `PROCESS_QUERY_LIMITED_INFORMATION` + `QueryFullProcessImageNameW` and fall back to
//!    `"class:<WindowClass>"` identities for PPL / driver-protected processes; icons decode through a
//!    never-drop fallback chain (`decode_hicon_with_fallback`).
//!
//! **Tier 0b — XAML-only trays (Win11 26100+):** no `ToolbarWindow32` exists (`com = 0`); the list is the
//! union of the `Shell_TrayWnd` `WM_COPYDATA` proxy and the durable `NotifyIconSettings` rows.
//! Measured on Win11 25H2: in Overlay mode (while `explorer.exe` is alive), a same-class `Shell_TrayWnd`
//! proxy receives **0** `Shell_NotifyIconW` calls even when `FindWindowW("Shell_TrayWnd")` resolves to it
//! and even when stacked `HWND_TOPMOST`, because `shell32` only delivers to the shell process's tray
//! window; the proxy is only effective when this shell runs without an `explorer.exe`-hosted tray (see
//! `replace-explorer-shell` Spike findings). Because hiding `Shell_TrayWnd` makes Explorer answer
//! "not registered" for every icon, a `NIM_DELETE` that lands inside the `TaskbarCreated` grace window
//! is treated as a re-registration cycle (registry row kept), and rows without rect / UIA / helper proof
//! survive on process liveness (`process_live_verified`) so 火绒 / Realtek / 汽水音乐 / GameViewer never
//! vanish. `shell-app --list-tray` dumps both tiers read-only.
//! 2. **Tier 1 (`HKCU\Control Panel\NotifyIconSettings` — Win11 22H2–25H2 native):**
//!    - Resolves KnownFolder `{GUID}\...` `ExecutablePath` values via `SHGetKnownFolderPath` +
//!      deterministic fallback mapping.
//!    - Filters strictly to live running processes (`CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)`
//!      with full-path match + exact `.exe` filename fallback for elevated processes such as
//!      `clash-verge.exe`).
//!    - Decodes Explorer's live `IconSnapshot` PNG bytes (`REG_BINARY`) into premultiplied
//!      [`IconRgba`] via Win32 WIC (`IWICImagingFactory`) with 64-bit byte-hash caching, falling
//!      back to `extract_icon_from_path(&resolved_exe, 32)`.
//!    - Discovers live tray owner `HWND` & `uCallbackMessage` across BOTH top-level windows
//!      (`EnumWindows`) and `HWND_MESSAGE` message-only windows (`FindWindowExW(HWND_MESSAGE)`),
//!      probing `Shell_NotifyIconGetRect` first and classifying dedicated tray helper classes
//!      (`tray_icon_window` / `tao_*` -> `WM_USER + 1001`, `TrayIcon*` / `*Systray*` /
//!      `Qt*QWindowTool*` / `wxWindowNR` / `vguiPopupWindow` / `WeChat*` -> `WM_USER + 1`).
//!    - Watches `NotifyIconSettings` via `RegNotifyChangeKeyValue` + 2.5s `WM_TIMER` liveness sweep.
//! 3. **Click Forwarding (`forward_tray_click`):**
//!    - Tier A: UIAutomation (`IUIAutomation` -> `NotifyIconView` -> `InvokePattern::Invoke`) on
//!      `LeftClick` / `RightClick` when the callback is unknown.
//!    - Tier B: Cross-thread foreground handoff (`AttachThreadInput`, `AllowSetForegroundWindow`,
//!      `SetForegroundWindow`; never `ShowWindow`) followed by the exact `PostMessageW` sequence
//!      in physical screen pixels, with **every** message using `Msg == u_callback_message`.
//!      `NOTIFYICON_VERSION_4` (`== 4` exactly) packs `MAKEWPARAM(anchor_x, anchor_y)` /
//!      `MAKELPARAM(event, uid)`; every other value (`0`, `3`, or a `uTimeout`-polluted number)
//!      uses the legacy `wParam = uid` / `lParam = event` layout. The anchor is the icon center x
//!      at the MenuBar bottom edge; the cursor is pinned to the icon center first.
//!    - Tier B': when `PostMessageW` fails with `ERROR_ACCESS_DENIED` (UIPI-elevated owner), the
//!      click is relayed through `explorer.exe`'s own `ToolbarWindow32` button (same Medium IL).
//!    - Tier C: `DoubleClick` / silent `LeftClick` only ever restore or focus an **existing** main
//!      window of that PID. Nothing is ever launched, and no shell-drawn substitute menu exists.


mod click;
mod core;
mod enumerate;
mod layout_store;
mod popup_guard;
mod proxy;
mod registry_sync;
mod state;
mod tap_client;
mod tap_protocol;
mod tracker;
mod types;
mod uia;

pub use click::{
    TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS,
    TRAY_ONDEMAND_REREGISTER_WAIT_MS,
    TrayHoverOwnerContext,
    can_receive_tray_hover,
    compute_tray_anchor_pt_phys,
    compute_tray_click_anchor_pt_phys,
    forward_tray_click,
    forward_tray_click_at,
    forward_tray_click_at_anchor,
    forward_tray_click_with_anchor,
    forward_tray_hover,
    forward_tray_hover_leave,
    forward_tray_hover_move,
    forward_tray_hover_move_immediate,
    forward_tray_hover_open,
    normalize_tray_protocol_version,
    pack_tray_click_messages,
    pack_tray_click_messages_with_anchor,
    pack_tray_params,
    pinned_cursor_pos_for_tray_click,
    request_tray_apps_reregister_via_proxy,
    resolve_tray_hover_owner_context,
    send_tray_wake_click,
    tray_click_event_sequence,
    tray_effective_callback_message,
    tray_icon_center_pt_phys,
    tray_uses_v3_protocol,
    tray_uses_v4_protocol,
};
pub use core::{
    FoundTrayToolbar,
    RawToolbarSlotSample,
    TRAY_UIPI_RELAY_STATE_RESTORE_MS,
    ToolbarIconFingerprint,
    TrayButtonFacts,
    TrayIconFrame,
    TrayPollResult,
    TrayScanner,
    classify_toolbar_tray_button,
    classify_tray_toolbar_ancestry,
    compute_tray_frame_hash,
    decode_tray_hicon_frame,
    diagnose_toolbar_tray_buttons,
    enumerate_all_toolbar_tray_items,
    enumerate_toolbar_tray_icons,
    find_tray_toolbars_detailed,
    icon_opaque_ratio,
    is_bluetooth_hint,
    is_security_center_hint,
    locate_tray_toolbar_button,
    normalize_tray_owner_hwnd,
    relay_tray_click_via_explorer_toolbar,
    tray_icon_has_visible_pixels,
    tray_icon_target_px_for_dpi,
};
pub use enumerate::{
    NisRowDiag,
    NisScanDiag,
    classify_tray_helper_window,
    diagnose_notify_icon_settings,
    enumerate_notify_icon_settings,
};
pub use layout_store::{
    TrayDragCommitResult,
    TrayLayoutConfig,
    TrayLayoutPartition,
    TrayLayoutStore,
    TrayStableKey,
    TrayZone,
    apply_tray_drag_reorder,
    apply_tray_zone_lists,
    decode_tray_layout_json,
    default_tray_layout_path,
    encode_tray_layout_json,
    flush_pending_tray_layout_writes,
    load_tray_layout,
    load_tray_layout_from_path,
    partition_tray_icons,
    save_tray_layout_async,
    save_tray_layout_atomic,
    save_tray_layout_to_path_async,
    sync_tray_layout_with_windows,
};
pub use popup_guard::{
    arm_tray_hover_popup_guard,
    arm_tray_menu_menubar_align,
    cancel_previous_tray_menu_owner,
    compute_clamped_tray_popup_origin,
    dismiss_lingering_hover_popups_excluding,
    force_grant_tray_foreground,
    is_cursor_over_tray_app_popup,
    is_cursor_over_tray_app_popup_excluding,
    snapshot_tray_app_visible_hwnds,
    stabilize_tray_app_popups,
    stabilize_tray_app_popups_excluding,
    tray_foreground_handoff_step,
};
pub use registry_sync::{
    rewrite_notify_icon_ui_order_list,
    select_notify_icon_reg_subkeys_for_sync,
    sync_notify_icon_layout_async,
    sync_notify_icon_promoted_async,
    sync_notify_icon_promoted_for_entry_async,
    sync_notify_icon_promoted_sync,
    sync_notify_icon_ui_order_sync,
};
pub use tap_client::{
    TRAY_TAP_HANDSHAKE_TIMEOUT_MS,
    TRAY_TAP_PIPE_INBOUND_BUFFER_BYTES,
    TRAY_TAP_REATTACH_BACKOFF_MS,
    TapClientEvent,
    TapClientStatus,
    TapEventCallback,
    TrayTapClient,
    emergency_stop_tray_tap,
    reattach_backoff_ms,
    resolve_tray_tap_dll_path,
    resolve_tray_tap_dll_path_from_exe,
    verify_pipe_client_pid,
};
pub use tap_protocol::{
    MAX_ICON_DIM,
    MAX_ICON_RGBA_LEN,
    MAX_INFO_TITLE_UTF8_LEN,
    MAX_INFO_UTF8_LEN,
    MAX_IPC_PAYLOAD_LEN,
    MAX_TIP_UTF8_LEN,
    ParsedRawShellTrayData,
    TAP_ABI_FLAG_DUAL_BG_RGBA,
    TAP_ABI_FLAG_WATCHDOG,
    TAP_DETACHED_PAYLOAD_LEN,
    TAP_FRAME_HEADER_LEN,
    TAP_HELLO_PAYLOAD_LEN,
    TAP_NIF_GUID,
    TAP_NIF_ICON,
    TAP_NIF_INFO,
    TAP_NIF_MESSAGE,
    TAP_NIF_REALTIME,
    TAP_NIF_SHOWTIP,
    TAP_NIF_STATE,
    TAP_NIF_TIP,
    TAP_NIM_ADD,
    TAP_NIM_DELETE,
    TAP_NIM_MODIFY,
    TAP_NIM_SETFOCUS,
    TAP_NIM_SETVERSION,
    TAP_NIS_HIDDEN,
    TAP_NIS_SHAREDICON,
    TAP_NOTIFY_ICON_FIXED_LEN,
    TRAY_TAP_ACTIVE_MAGIC,
    TRAY_TAP_ACTIVE_SHM_NAME,
    TRAY_TAP_CONFIG_MAGIC,
    TRAY_TAP_DETACH_MSG_NAME,
    TRAY_TAP_HOOK_EXPORT_NAME,
    TRAY_TAP_IPC_MAGIC,
    TRAY_TAP_PROTOCOL_VERSION,
    TRAY_TAP_SHELL_MAGIC,
    TRAY_TAP_SHELL_MIN_BYTES,
    TRAY_TAP_SHM_VERSION,
    TapCodecError,
    TapDetachReason,
    TapFrame,
    TapFrameHeader,
    TapFrameKind,
    TapHello,
    TapIconRgba,
    TapNotifyIcon,
    TrayTapActive,
    TrayTapSharedConfig,
    decode_tap_frame,
    decode_tap_frame_header,
    decode_tap_frame_payload,
    decode_utf16_nul,
    encode_tap_frame,
    encode_utf16_fixed,
    guid_from_windows_bytes,
    parse_raw_shell_tray_data,
    sign_extend_win32_handle32,
    tray_tap_config_shm_name,
    tray_tap_pipe_name,
    tray_tap_stop_event_name,
};
pub use tracker::{
    NotifyItem,
    TrayTracker,
};
pub use types::{
    AWT_TRAY_CALLBACK_MSG,
    BLANK_FRAME_HASH,
    CHROMIUM_TRAY_CALLBACK_MSG,
    CLSID_TRAY_NOTIFY,
    ELECTRON_TRAY_CALLBACK_MSG,
    IID_INOTIFICATION_CB,
    IID_ITRAY_NOTIFY_LEGACY,
    IID_ITRAY_NOTIFY_WIN8PLUS,
    MergedToolbarTrayItem,
    NIN_POPUPCLOSE,
    NIN_POPUPOPEN,
    NIS_HIDDEN_FLAG,
    NOTIFYICON_VERSION_3,
    NotifyIconRegRecord,
    QT_TRAY_CALLBACK_MSG,
    RawToolbarTrayItem,
    SCITER_TRAY_CALLBACK_MSG,
    ShellTrayBalloonEvent,
    TAO_TRAY_CALLBACK_MSG,
    TBSTATE_HIDDEN_FLAG,
    TRAY_BLINK_IDLE_CLEAR_MS,
    TRAY_BLINK_RECHECK_MS,
    TRAY_BLINK_WINDOW_MS,
    TRAY_CLASS_IDENTITY_PREFIX,
    TRAY_GHOST_HOLD_MS,
    TRAY_ICON_VISIBLE_ALPHA_THRESHOLD,
    TRAY_LAYOUT_SCHEMA_VERSION,
    TRAY_POLL_INTERVAL_MS,
    TrayBalloonCallback,
    TrayButtonDiag,
    TrayButtonOutcome,
    TrayClickKind,
    TrayClickOutcome,
    TrayFilterReason,
    TrayIconEntry,
    TrayIdentityKind,
    TrayMergeReport,
    TrayPackedMessage,
    TrayProxyMode,
    TrayRuntimeKey,
    TrayScreenRectMap,
    TrayToolbarContainer,
    TrayToolbarContainerDiag,
    TrayToolbarScanDiag,
    WINFORMS_TRAY_CALLBACK_MSG,
    decode_png_bytes_wic,
    default_is_promoted_for_source,
    encode_rgba_png_wic,
    explorer_tray_is_rendering,
    is_class_identity,
    merge_toolbar_tray_items,
    merge_toolbar_tray_items_with_report,
    parse_guid_str,
    resolve_notify_icon_exe_path,
};
pub use uia::release_thread_tray_uia;

#[allow(unused_imports)]
pub(crate) use core::{
    downscale_icon_rgba,
    parse_traydata_version,
};
#[allow(unused_imports)]
pub(crate) use popup_guard::{
    is_tray_popup_or_flyout_candidate,
    on_tray_menu_align_win_event,
    set_window_pos_topmost_with_foreground_rights,
};
#[allow(unused_imports)]
pub(crate) use proxy::{
    ParsedNotifyIconRectQuery,
    ParsedShellTrayEvent,
    broadcast_taskbar_created,
    describe_tray_list,
    emergency_destroy_tray_proxy,
    has_active_tray_proxy,
    parse_notify_icon_rect_query,
    parse_shell_tray_copydata,
    promote_active_tray_proxy_zorder,
    reassert_tray_proxy_topmost,
};
#[allow(unused_imports)]
pub(crate) use state::{
    NisDeleteEvictionInput,
    nis_delete_evicts_row,
};
pub(crate) use types::decode_image_bytes_wic;
#[allow(unused_imports)]
pub(crate) use uia::tray_uia_label_matches;

/// Returns `true` when `file_name_lower` belongs to the WindowsEx shell executable itself,
/// covering both source/dev builds (`shell-app.exe`) and branded release executables
/// (`WindowsEx.exe` / `WindowsEx-*.exe`).
#[inline]
pub(super) fn is_self_shell_exe(file_name_lower: &str) -> bool {
    file_name_lower == "shell-app.exe"
        || file_name_lower == "windowsex.exe"
        || (file_name_lower.starts_with("windowsex-") && file_name_lower.ends_with(".exe"))
}

#[cfg(test)]
mod tests;
