//! Window activation, cycling, de-elevated launch, and lifecycle close/minimize/quit actions.

mod focus;
mod launch;
mod lifecycle;

pub use focus::{
    CycleWindowCandidate, activate_or_toggle_app, cycle_foreground_app_windows,
    force_grant_window_foreground, restore_window_preserve_others, select_next_cycle_window,
};
pub(crate) use focus::{activate_non_minimized_hwnd, focus_window_hwnd};

pub use launch::{launch_new_window, launch_path_deelevated};

pub use lifecycle::{
    close_all_windows, close_all_windows_for_app_hwnd, force_quit_app, force_quit_app_by_hwnd,
    minimize_all_windows, minimize_all_windows_for_app_hwnd, quit_app, quit_pids_safely,
};
pub(crate) use lifecycle::post_polite_close_to_hwnd;
#[cfg(test)]
pub(super) use lifecycle::is_uwp_frame_host_process;
