//! Closed-loop unit & integration tests for Windows System Tray:
//! 1. 3-container (`SysPagerPromoted` + `TrayNotifyDirect` + `OverflowWindow`) merge, `(hwnd, uID)`
//!    deduplication, and `TBSTATE_HIDDEN` / invalid-HWND zombie filtering;
//! 2. `IsPromoted` & container-source initial partitioning rules;
//! 3. `TrayStableKey` precedence, normalization, and single-icon dynamic `uID` fallback;
//! 4. Dual-zone partitioning, cross-divider `Pinned <-> Collapsible` switching, same-zone reorder,
//!    and offline key preservation;
//! 5. `tray_layout.json` roundtrip, corruption recovery, atomic write, and async coalescing;
//! 6. `HKCU\Control Panel\NotifyIconSettings` `IsPromoted` subkey selector;
//! 7. Screen-anchor click parameter packing (`NIN_SELECT`, `WM_LBUTTONUP`, `WM_CONTEXTMENU`,
//!    `WM_RBUTTONUP`) across v0/v3/v4 and negative multi-monitor coordinates.

use std::path::PathBuf;
use std::time::Duration;

use shell_win32::tray::{
    BLANK_FRAME_HASH, MergedToolbarTrayItem, NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3,
    NotifyIconRegRecord, QT_TRAY_CALLBACK_MSG, RawToolbarSlotSample, RawToolbarTrayItem,
    TBSTATE_HIDDEN_FLAG, TRAY_BLINK_IDLE_CLEAR_MS, TRAY_BLINK_RECHECK_MS, TRAY_GHOST_HOLD_MS,
    TRAY_LAYOUT_SCHEMA_VERSION, TrayClickKind, TrayIconEntry, TrayIconFrame, TrayLayoutConfig,
    TrayLayoutStore, TrayScanner, TrayStableKey, TrayToolbarContainer, TrayZone,
    apply_tray_drag_reorder, apply_tray_zone_lists, classify_tray_helper_window,
    compute_tray_anchor_pt_phys, compute_tray_frame_hash, decode_tray_hicon_frame,
    decode_tray_layout_json, default_is_promoted_for_source, encode_tray_layout_json,
    enumerate_notify_icon_settings, flush_pending_tray_layout_writes, load_tray_layout_from_path,
    merge_toolbar_tray_items, pack_tray_click_messages_with_anchor, partition_tray_icons,
    rewrite_notify_icon_ui_order_list, save_tray_layout_atomic, save_tray_layout_to_path_async,
    select_notify_icon_reg_subkeys_for_sync, sync_tray_layout_with_windows,
};
use shell_win32::{IconRgba, ScreenRectPx};
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICON_VERSION_4};
use shell_win32::{TrayClickOutcome, forward_tray_click_at};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

mod common;
mod enumeration_and_click;
mod layout_and_sync;
mod scanner_blink;
mod toolbar_merge;
