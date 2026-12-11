use super::*;
use crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK as LIVE_TRAY_SINGLETON_TEST_LOCK;

use crate::ComGuard;
use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::icons::IconRgba;
use crate::raii::OwnedHandle;
use crate::window_tracker::{ScreenRectPx, SystemLocale, normalize_path_key};
use std::thread;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{COLORREF, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA, GWL_EXSTYLE, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HICON, HWND_MESSAGE, HWND_TOPMOST, IsWindow, IsWindowVisible, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, RegisterClassExW, RegisterWindowMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SendMessageTimeoutW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, TranslateMessage, WM_APP, WM_CANCELMODE, WM_CLOSE, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_POPUP, WS_THICKFRAME};
use windows::core::{GUID, Interface, PCWSTR, w};

use super::click::{TEST_APP_DATA_DIR, attach_version_to_verified_callback, forget_tray_reregister_useless, lookup_learned_rect_query_owner, lookup_verified_tray_callback, mark_tray_reregister_useless, record_verified_tray_callback, reset_persisted_tray_caches_for_test, tray_owner_thread_in_menu_mode, tray_reregister_known_useless, verified_tray_callbacks};
use super::core::{TrayBlinkTracker, TrayData64};
use super::enumerate::{CandidateWindow, ExplorerRectProbeResult, ExplorerRectSizeProbe, NisDedupeContext, NisItemMeta, RawNotifyIconRegEntry, build_explorer_rect_probe_payload, build_nis_identity_order_and_promoted_maps, classify_explorer_rect_probe, classify_explorer_rect_size_lresult, classify_nis_rows, classify_tray_helper_window_meta, current_desktop_session_id, dedupe_nis_rows, deduplicate_shared_chevron_rect_coords, enumerate_notify_icon_settings_cached, huorong_popblock_tray_callback_msg, is_dedicated_tray_exe, is_excluded_tray_exe, is_pid_in_current_desktop_session, is_plumbing_window_class, nis_candidate_dedup_key, parse_notify_icon_ui_order_list, probe_explorer_notify_icon_rect_status, probe_notify_icon_hwnd_rect_status, process_matches_desktop_session, query_explorer_rect_probe_context, read_all_notify_icon_reg_entries, read_hwnd_class, rect_probe_uid_candidates, resolve_effective_nis_promoted, resolve_windows_show_all_tray_icons, sanitize_tray_tooltip, select_best_tray_helper_candidate, select_dedicated_tray_fallback_owner, should_include_unmatched_nis_item, snapshot_running_processes};
use super::popup_guard::{ACTIVE_TRAY_POPUP_GUARD_GEN, ACTIVE_TRAY_POPUP_GUARD_TID, arm_tray_popup_session_guard, cancel_active_tray_popup_guard, force_dismiss_lingering_tray_popups, is_cursor_over_tray_popups_with_pids, query_monitor_bounds_near, record_transient_tray_popups, snapshot_tray_visible_hwnds_with_pids, stabilize_tray_popups_with_pids};
use super::proxy::{ACTIVE_PROXY_TRAY_HWND, PendingProxyEvent, TrayProxyThread, TrayProxyWindowData, borrow_tray_proxy_data, destroy_tray_proxy_hwnd, drain_pending_proxy_events, explorer_copydata_timeout_ms, explorer_tray_notify_timeout_ms, is_excluded_proxy_exe, lookup_proxy_screen_rect, rehide_taskbars_after_proxy_broadcast_with, should_enable_tray_proxy, should_skip_taskbar_created_target, store_tray_proxy_data, tray_proxy_wnd_proc};
use super::state::{LocalTrayLayoutEntry, ProxyRectIdentity, ProxyTrayRecord, ProxyVisualState, TrayState, format_guid, make_tray_id, should_prune_proxy_record, update_proxy_explorer_sync_state};
use super::tracker::{NOTIFICATION_CB_VTBL, NotificationCbObject, TrayNotifyConnection, cb_release};
use super::types::{COPYDATA_APPBAR, COPYDATA_TRAY_GET_RECT, COPYDATA_TRAY_NOTIFY, DEFAULT_TRAY_CALLBACK_MSG, EXPLORER_BLUETOOTH_TRAY_GUID, EXPLORER_SAFELY_REMOVE_HARDWARE_GUID, ExplorerAllowlistedTrayGuid, NIF_GUID_FLAG, NIF_ICON_FLAG, NIF_MESSAGE_FLAG, NIF_STATE_FLAG, NIF_TIP_FLAG, PNG_MAGIC, SELF_REGISTRY_WRITE_DEBOUNCE_MS, SHELL_TRAY_DATA_SIGNATURE, WM_TRAY_DRAIN_PROXY, WU_TRAY_CALLBACK_MSG, default_tooltip_for_explorer_guid, default_tooltip_for_explorer_guid_locale, explorer_allowlisted_fallback_target, is_bluetooth_notification_area_enabled_value, monotonic_ms_now, remaining_self_write_debounce_ms};
use super::uia::{ExplorerUiaMatch, ExplorerUiaTrayHint, TRAY_UIA_OVERFLOW_FAST_POLL_MS, TRAY_UIA_OVERFLOW_POLL_MS, TRAY_UIA_OVERFLOW_WAIT_MS, TRAY_UIA_XAML_READY_WAIT_MS, UiaTrayIconMeta, decode_explorer_rect_lresults, escape_tray_label, find_explorer_tray_content_bridge, is_uia_tray_icon_element, match_explorer_uia_hint_status, match_overflow_entry_by_anchors, matches_explorer_uia_hint, normalized_exe_label_key, query_explorer_live_uia_tray_hints_in_hosts, select_direct_tray_icon_index, send_explorer_rect_probe, should_fallback_explorer_bluetooth_after_post, tray_uia_rect_matches, try_invoke_tray_icon_uia_in_hosts, uia_match_exe_stem, unescape_tray_label, with_thread_tray_uia};

fn empty_tray_state_for_test() -> TrayState {
    TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(32),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: Vec::new(),
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override: Arc::new(Mutex::new(None)),
        pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
        nis_initialized: true,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only: true,
        initial_summary_logged: true,
        last_logged_membership: Vec::new(),
        icon_target_px: 32,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: true,
        shared_snapshot: Arc::new(RwLock::new(Vec::new())),
        proxy_identities: Arc::new(RwLock::new(Vec::new())),
        on_change: Arc::new(|_| {}),
    }
}

fn sample_entry(version: u32, callback_message: u32) -> TrayIconEntry {
    TrayIconEntry {
        id: "test:1".into(),
        hwnd: 0x1234,
        uid: 42,
        callback_message,
        version,
        exe_name: "steam.exe".into(),
        tooltip: "Steam".into(),
        icon: None,
        guid: None,
        is_visible: true,
        is_promoted: false,
        ..Default::default()
    }
}

mod proxy_tests;
mod click_packing_tests;
mod callback_probe_tests;
mod popup_guard_tests;
mod enumerate_tests;
mod uia_tests;
mod icon_tests;
mod tracker_tests;
mod nis_eviction_tests;
mod nis_dedupe_tests;
mod state_layout_tests;
mod tap_embedded_dll_tests;
