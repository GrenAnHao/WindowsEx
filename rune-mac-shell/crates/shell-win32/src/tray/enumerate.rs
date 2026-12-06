mod dedupe;
mod processes;
mod rect_probe;
mod registry;
mod scan;
mod windows;

pub use scan::{
    NisRowDiag, NisScanDiag, diagnose_notify_icon_settings, enumerate_notify_icon_settings,
};
pub use windows::classify_tray_helper_window;

pub(in crate::tray) use dedupe::{
    NisDedupeContext, NisItemMeta, classify_nis_rows, dedupe_nis_rows, log_nis_merge_drops,
    should_include_unmatched_nis_item,
};
pub(in crate::tray) use processes::{
    snapshot_pid_to_exe_name_lower, snapshot_running_exe_pids, snapshot_running_processes,
};
pub(in crate::tray) use rect_probe::{
    ExplorerRectProbeResult, build_explorer_rect_probe_payload,
    deduplicate_shared_chevron_rect_coords, is_entry_registered_in_explorer,
    probe_entry_explorer_rect_status, probe_notify_icon_guid_rect, probe_notify_icon_hwnd_rect,
    resolve_owner_from_candidates,
};
pub(in crate::tray) use registry::{
    find_notify_icon_snapshot_icon, is_windows_show_all_tray_icons_enabled,
    lookup_cached_identity_value, reg_read_binary, reg_read_dword, reg_read_sz,
    sanitize_tray_tooltip,
};
pub(in crate::tray) use scan::{NisScanOutput, enumerate_notify_icon_settings_cached};
pub(in crate::tray) use windows::{
    classify_tray_helper_window_meta, collect_process_windows, is_plumbing_window_class,
    read_hwnd_class,
};

#[cfg(test)]
pub(in crate::tray) use processes::{
    current_desktop_session_id, is_pid_in_current_desktop_session, process_matches_desktop_session,
};
#[cfg(test)]
pub(in crate::tray) use rect_probe::{
    ExplorerRectSizeProbe, classify_explorer_rect_probe, classify_explorer_rect_size_lresult,
    probe_explorer_notify_icon_rect_status, probe_notify_icon_hwnd_rect_status,
    query_explorer_rect_probe_context, rect_probe_uid_candidates,
    select_best_tray_helper_candidate, select_dedicated_tray_fallback_owner,
};
#[cfg(test)]
pub(in crate::tray) use registry::{
    RawNotifyIconRegEntry, build_nis_identity_order_and_promoted_maps, is_excluded_tray_exe,
    nis_candidate_dedup_key, parse_notify_icon_ui_order_list, read_all_notify_icon_reg_entries,
    resolve_effective_nis_promoted, resolve_windows_show_all_tray_icons,
};
#[cfg(test)]
pub(in crate::tray) use windows::{
    CandidateWindow, huorong_popblock_tray_callback_msg, is_dedicated_tray_exe,
};
