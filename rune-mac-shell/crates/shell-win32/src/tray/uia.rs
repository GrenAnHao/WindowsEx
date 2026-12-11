mod client;
mod hints;
mod invoke;
mod labels;
mod matching;
mod native_show;

pub use client::release_thread_tray_uia;
pub(crate) use matching::tray_uia_label_matches;

pub(in crate::tray) use hints::{
    ExplorerUiaTrayHint, match_explorer_uia_hint_status, matches_explorer_uia_hint,
    query_explorer_live_uia_tray_hints,
};
pub(in crate::tray) use invoke::try_invoke_tray_icon_uia;
pub(in crate::tray) use labels::{
    LAST_MODIFY_LABEL_LEARN_MS, learned_overflow_tray_labels, normalized_exe_label_key,
    persist_tray_label,
};
pub(in crate::tray) use matching::{
    send_explorer_rect_probe, should_fallback_explorer_bluetooth_after_post, uia_match_exe_stem,
};

#[cfg(test)]
pub(in crate::tray) use client::with_thread_tray_uia;
#[cfg(test)]
pub(in crate::tray) use hints::{ExplorerUiaMatch, query_explorer_live_uia_tray_hints_in_hosts};
#[cfg(test)]
pub(in crate::tray) use invoke::{
    UiaTrayIconMeta, match_overflow_entry_by_anchors, select_direct_tray_icon_index,
    try_invoke_tray_icon_uia_in_hosts,
};
#[cfg(test)]
pub(in crate::tray) use labels::{
    TRAY_LABELS_LOADED, escape_tray_label, learned_tray_labels_by_exe, unescape_tray_label,
};
#[cfg(test)]
pub(in crate::tray) use matching::{
    decode_explorer_rect_lresults, find_explorer_tray_content_bridge, is_uia_tray_icon_element,
    tray_uia_rect_matches,
};
#[cfg(test)]
pub(in crate::tray) use native_show::{
    TRAY_UIA_OVERFLOW_FAST_POLL_MS, TRAY_UIA_OVERFLOW_POLL_MS, TRAY_UIA_OVERFLOW_WAIT_MS,
    TRAY_UIA_XAML_READY_WAIT_MS,
};
