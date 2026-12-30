//! Taskbar window enumeration, foreground inspection, `.lnk` shortcuts, and Dock slot merging.

mod filter;
mod identity;
mod live_windows;
mod matching;
mod merge;
mod shortcuts;
mod types;

pub use filter::{
    ForegroundWindowProps, WindowFilterInput, has_tasklist_deleted_prop,
    is_eligible_foreground_menubar_window, is_empty_immersive_shell_host,
    is_manageable_foreground_window, is_shell_desktop_or_taskbar_class,
    is_taskbar_eligible_window, is_taskbar_eligible_window_with_props,
};
pub use identity::{
    canonical_app_family_stem, extract_app_install_dirs, extract_msix_package_family_name,
    extract_profile_directory_arg, extract_squirrel_process_start_arg,
    is_file_explorer_identity, is_packaged_msix_aumid, is_protected_windows_apps_package_path,
    native_file_explorer_name, normalize_explorer_display_title, normalize_helper_exe_path,
    normalize_path_key, resolve_app_family_stem, safe_dock_launch_path, squirrel_stub_matches,
};
pub(crate) use identity::normalize_app_id;
#[cfg(test)]
pub(in crate::window_tracker) use identity::friendly_app_name;

pub use live_windows::{
    enumerate_taskbar_windows, get_foreground_hwnd_fast, get_foreground_info,
    query_hwnd_exe_path_cached, query_process_exe_path_cached,
};
pub(crate) use live_windows::{
    has_window_title_nonblocking, query_process_exe_and_aumid, query_window_aumid,
    read_window_class, read_window_title_nonblocking,
};
pub(super) use live_windows::{
    enumerate_taskbar_window_records, query_single_taskbar_window_record, read_dwm_cloaked,
    resolve_effective_pid,
};

pub use matching::{best_pinned_match, pinned_match_score};
pub use merge::{DockOrderTracker, merge_pinned_and_running};
pub use shortcuts::{
    load_pinned_shortcuts_from_dir, load_pinned_taskbar_shortcuts, resolve_shortcut_target_meta,
};
pub(super) use shortcuts::resolve_lnk_if_existing;
pub use types::{
    DockAppEntry, DockSnapshot, DockWindowItem, ForegroundInfo, PinnedShortcut, RunningWindowInfo,
    ShortcutTargetMeta,
};
