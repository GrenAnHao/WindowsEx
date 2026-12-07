//! Pure & Win32 Dock Click, Modifier Matrix, App Hide/Unhide, and File Drop Handling.
//!
//! Models macOS Sequoia / Tahoe Dock click behavior cleanly via [`decide_dock_click`] and
//! [`execute_dock_click`] over [`WindowActionOps`], allowing deterministic unit & spec testing
//! without requiring live OS windows while providing [`Win32WindowActionOps`] for runtime use.

mod decision;
mod hidden_registry;
mod restore_ops;
#[cfg(test)]
mod tests;
mod win32_ops;

pub use decision::{
    DockClickAction, DockClickInput, DockClickOutcome, DockModifiers, DockWindowInfo,
    OtherAppWindows, decide_dock_click, dock_rect_non_empty, order_minimize_hwnds_secondary_first,
};
pub use hidden_registry::{
    all_hidden_app_hwnds, clear_app_hidden_hwnds, hidden_app_hwnds, is_hwnd_app_hidden,
    prune_dead_app_hidden_hwnds, record_app_hidden_hwnds, restore_all_app_hidden_windows,
};
pub use restore_ops::{
    AtomicRestoreOps, AtomicRestoreOutcome, RestoreFallbackReason, Win32AtomicRestoreOps,
    WindowActionOps, execute_atomic_restore_via_window_ops, execute_dock_click,
    restore_minimized_window_atomic, restore_minimized_window_atomic_with,
};
pub use win32_ops::{
    Win32WindowActionOps, collect_dock_windows_for_app, format_launch_file_arguments,
    launch_reopen_fallback, minimize_foreground_app_windows, open_files_with_app,
    restore_or_reopen_hwnd, try_activate_restored_hwnd,
};
