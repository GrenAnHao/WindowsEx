//! Public runtime data types for a live tray slot: the proxy mode, a balloon notification event,
//! the per-icon [`TrayIconEntry`], click kinds/outcomes, and the packed Win32 message / screen-rect
//! shapes handed to callers.

use std::collections::HashMap;
use std::sync::Arc;

use crate::icons::IconRgba;
use crate::window_tracker::ScreenRectPx;

/// Balloon notification event observed from `Shell_NotifyIconW` (`NIF_INFO`).
///
/// An empty `body` signals an explicit balloon withdrawal (`szInfo == ""`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellTrayBalloonEvent {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub protocol_version: u32,
    pub exe_name: String,
    pub title: String,
    pub body: String,
    pub info_flags: u32,
    /// Optional straight-alpha RGBA8888 icon (`(width, height, pixels)`).
    pub icon_rgba: Option<(u32, u32, Vec<u8>)>,
}

/// Callback invoked when `TrayTracker` observes a `NIF_INFO` balloon notification or withdrawal.
pub type TrayBalloonCallback = Arc<dyn Fn(ShellTrayBalloonEvent) + Send + Sync>;

/// Controls whether [`TrayTracker`](super::super::tracker::TrayTracker) registers a persistent
/// `Shell_TrayWnd` `WM_COPYDATA` proxy on startup or defers proxy window creation until explicitly
/// requested (preserving WinUI 3 native taskbar flyouts such as Quick Settings and Calendar when
/// `OnDemand` is selected).
///
/// Note: in Overlay mode (while `explorer.exe` is alive), competing for `HWND_TOPMOST` Z-order
/// does **not** intercept `Shell_NotifyIconW` (measured 0 hits from new processes, because
/// `shell32` only delivers to the shell process's tray window); the proxy is only effective when
/// no `explorer.exe`-hosted tray is present (see `replace-explorer-shell` Spike findings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrayProxyMode {
    #[default]
    Persistent,
    OnDemand,
}

/// Runtime identity of a live tray slot: `(normalized_owner_hwnd, u_id)`.
pub type TrayRuntimeKey = (isize, u32);

/// Public representation of a live Windows system tray (`Shell_NotifyIcon`) icon.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrayIconEntry {
    pub id: String,
    pub hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub exe_name: String,
    pub tooltip: String,
    pub icon: Option<IconRgba>,
    pub guid: Option<String>,
    pub is_visible: bool,
    pub is_promoted: bool,
    /// Fast 64-bit pixel hash of the current frame ([`BLANK_FRAME_HASH`](super::BLANK_FRAME_HASH)
    /// `== 0` when blank/absent; guaranteed non-zero for any visible frame).
    pub frame_hash: u64,
    /// Per-slot monotonic frame revision; increments only when `frame_hash` changes.
    pub frame_revision: u64,
    /// `true` during an [`TrayIconFrame::IntentionalBlank`](super::super::core::TrayIconFrame)
    /// blink-off frame or an active `1200 ms` In-Place Ghost Hold. UI must skip both image pixels
    /// and monogram fallback while preserving the exact fixed `22x22 DIP` slot box (`0.0 px`
    /// layout jitter).
    pub is_blank_frame: bool,
    /// `true` while automatic blink detection is active (`>= 2` hash switches within `1.6 s`),
    /// clearing after `2.2 s` idle or immediately on user left/right click.
    pub is_blinking: bool,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

/// Mouse interaction kind forwarded to a system tray icon's owning window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickKind {
    LeftClick,
    DoubleClick,
    RightClick,
}

/// Outcome of forwarding a tray click to the owning application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickOutcome {
    Delivered,
    UipiBlocked,
    NotFound,
}

/// Live physical-pixel MenuBar screen bounds for tray icons and the collapse/expand chevron,
/// returned to apps that invoke `Shell_NotifyIconGetRect` (`WM_COPYDATA`, `dwData == 3`).
#[derive(Debug, Clone, Default)]
pub struct TrayScreenRectMap {
    pub items: HashMap<String, ScreenRectPx>,
    pub chevron: Option<ScreenRectPx>,
}

/// A single Win32 notification message packed for `PostMessageW` to a tray icon owner HWND.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayPackedMessage {
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
}
