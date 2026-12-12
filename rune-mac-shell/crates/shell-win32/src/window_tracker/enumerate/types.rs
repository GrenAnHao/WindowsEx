//! Core data structures for enumerated running windows, pinned shortcuts, and Dock snapshots.

use std::path::PathBuf;

/// Individual window belonging to a [`DockAppEntry`], exposed for Dock context menus
/// and multi-window switching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockWindowItem {
    pub hwnd: isize,
    pub title: String,
    pub is_active: bool,
    pub is_minimized: bool,
}

/// Unified Dock application item representing either a pinned app, a running app, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockAppEntry {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
    pub hwnds: Vec<isize>,
    pub windows: Vec<DockWindowItem>,
    pub is_pinned: bool,
    pub is_running: bool,
    pub is_active: bool,
    pub is_flashing: bool,
    /// Active unread badge count inferred from window titles + Action Center toasts (`0` = hidden).
    pub unread_count: u32,
    /// Monotonic discovery sequence for unpinned running apps (`0` for pinned slots).
    pub first_seen_seq: u64,
}

/// Active foreground application metadata for the macOS-style Top MenuBar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ForegroundInfo {
    pub app_name: String,
    pub window_title: String,
    pub process_name: String,
    pub hwnd: isize,
}

/// Consistent snapshot of the live Dock model and foreground app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DockSnapshot {
    pub apps: Vec<DockAppEntry>,
    pub foreground: ForegroundInfo,
    pub revision: u64,
}

/// Parsed pinned taskbar `.lnk` shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedShortcut {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: PathBuf,
    pub profile_directory: Option<String>,
}

/// Metadata collected for a single running taskbar-eligible window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunningWindowInfo {
    pub hwnd: isize,
    pub app_id: String,
    /// Window-level AppUserModelID (`SHGetPropertyStoreForWindow` -> `PKEY_AppUserModel_ID`).
    pub window_aumid: Option<String>,
    /// Process-level AppUserModelID (`GetApplicationUserModelId`).
    pub process_aumid: Option<String>,
    pub title: String,
    pub app_name: String,
    pub exe_path: Option<PathBuf>,
    pub profile_directory: Option<String>,
    pub is_minimized: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::window_tracker) struct LnkResolvedMeta {
    pub(in crate::window_tracker) exe_path: Option<PathBuf>,
    pub(in crate::window_tracker) aumid: Option<String>,
    pub(in crate::window_tracker) profile_directory: Option<String>,
    pub(in crate::window_tracker) squirrel_process_start: Option<String>,
}

/// Resolved shortcut metadata extracted from an on-disk `.lnk` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortcutTargetMeta {
    pub exe_path: Option<PathBuf>,
    pub aumid: Option<String>,
    pub profile_directory: Option<String>,
    pub squirrel_process_start: Option<String>,
}
