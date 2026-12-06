//! Read-only diagnostics surfaced by `shell-app --list-tray`: the per-button filter reason and
//! outcome, owner identity kind, source `ToolbarWindow32` container, and the full scan snapshot.

use std::fmt;

use super::merge::MergedToolbarTrayItem;

/// Win32 `TBSTATE_HIDDEN` (`0x08`) toolbar button state flag. On Windows 11 22H2+ XAML tray hosts and
/// whenever `Shell_TrayWnd` is `SW_HIDE`-den, `explorer.exe` flags many perfectly live promoted /
/// overflow buttons with this bit, so it is **not** a drop criterion on its own; see
/// [`classify_toolbar_tray_button`](super::super::core::classify_toolbar_tray_button).
pub const TBSTATE_HIDDEN_FLAG: u8 = 0x08;

/// Why a raw `ToolbarWindow32` button was excluded from the live System Tray list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayFilterReason {
    /// `TRAYDATA.dw_state & NIS_HIDDEN != 0` — the application explicitly hid its own icon.
    NisHidden,
    /// `hIcon == 0 && (fsState & TBSTATE_HIDDEN)` — empty placeholder slot.
    EmptyPlaceholderSlot,
    /// `TRAYDATA.hwnd == 0`.
    NullOwnerHwnd,
    /// `!IsWindow(normalized_hwnd)` — owning window destroyed (zombie button).
    DeadOwnerHwnd,
    /// `explorer.exe`-owned internal placeholder (volume / network / battery / action center /
    /// IME) flagged `TBSTATE_HIDDEN`; already rendered by our native status area.
    ExplorerInternalHidden,
    /// `explorer.exe`-owned non-allowlisted chrome (no Bluetooth / Security Center identity).
    ExplorerChrome,
    /// Our own `shell-app.exe` proxy / helper windows.
    SelfShellApp,
    /// Third-party button flagged `TBSTATE_HIDDEN` in EVERY `ToolbarWindow32` container it
    /// appears in: a `NIS_HIDDEN` helper registration (WeChat / NVIDIA secondary icon) that
    /// Explorer never renders — keeping it produced duplicate tray icons.
    HiddenInAllContainers,
}

impl TrayFilterReason {
    /// Stable machine-readable slug used by `--list-tray` output and unit tests.
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::NisHidden => "NisHidden",
            Self::EmptyPlaceholderSlot => "EmptyPlaceholderSlot",
            Self::NullOwnerHwnd => "NullOwnerHwnd",
            Self::DeadOwnerHwnd => "DeadOwnerHwnd",
            Self::ExplorerInternalHidden => "ExplorerInternalHidden",
            Self::ExplorerChrome => "ExplorerChrome",
            Self::SelfShellApp => "SelfShellApp",
            Self::HiddenInAllContainers => "HiddenInAllContainers",
        }
    }
}

impl fmt::Display for TrayFilterReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

/// Final disposition of one raw `ToolbarWindow32` button after visibility classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayButtonOutcome {
    /// Survived every filter; `is_promoted` is the initial `Pinned` / `Collapsible` zone.
    Kept { is_promoted: bool },
    /// Dropped for [`TrayFilterReason`].
    Filtered(TrayFilterReason),
}

/// Kind of stable identity resolved for a tray owner whose process image path is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayIdentityKind {
    /// Full executable path via `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` +
    /// `QueryFullProcessImageNameW`.
    ExePath,
    /// `GetClassNameW(owner_hwnd)` fallback (`"class:<WindowClass>"`) for PPL / driver-protected
    /// processes where even limited-information `OpenProcess` is denied.
    WindowClass,
    /// Neither path nor class could be resolved.
    None,
}

impl TrayIdentityKind {
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::ExePath => "exe",
            Self::WindowClass => "class",
            Self::None => "none",
        }
    }
}

/// Prefix used in `TrayIconEntry::exe_name` / `TrayStableKey` when only the owner window class is
/// known (e.g. `"class:HipsTrayWnd"`, stable key `"class:hipstraywnd#1"`).
pub const TRAY_CLASS_IDENTITY_PREFIX: &str = "class:";

/// Returns `true` when `identity` is a `"class:<WindowClass>"` stable identity rather than an
/// executable path.
#[inline]
pub fn is_class_identity(identity: &str) -> bool {
    identity.trim_start().starts_with(TRAY_CLASS_IDENTITY_PREFIX)
}

/// Read-only per-button diagnostic row emitted by `shell-app --list-tray`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrayButtonDiag {
    pub container: TrayToolbarContainer,
    pub toolbar_hwnd: isize,
    pub button_index: usize,
    /// Raw 64-bit `TRAYDATA.hwnd` exactly as read from `explorer.exe`.
    pub raw_owner_hwnd: u64,
    /// Low-32-bit normalized owner `HWND`.
    pub owner_hwnd: isize,
    pub hwnd_valid: bool,
    pub owner_pid: u32,
    pub identity_kind: TrayIdentityKind,
    /// Executable path or `"class:<WindowClass>"` (empty when neither resolved).
    pub identity: String,
    /// Raw owner window class name (always probed; useful even when an exe path exists).
    pub class_name: String,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    /// `TBBUTTON.fsState` (bit `0x08` = `TBSTATE_HIDDEN`).
    pub fs_state: u8,
    /// `TRAYDATA.dw_state` (offset `16..20`; bit `0x01` = `NIS_HIDDEN`).
    pub dw_state: u32,
    pub h_icon: isize,
    pub tooltip: String,
    pub reg_subkey: Option<String>,
    pub reg_initial_tooltip: Option<String>,
    pub reg_is_promoted: Option<bool>,
    /// Decoded icon dimensions, or `None` when every fallback stage failed.
    pub icon_size: Option<(u32, u32)>,
    /// Ratio of non-transparent pixels in the decoded icon (`0.0..=1.0`); `0.0` when undecodable.
    pub icon_opaque_ratio: f32,
    pub outcome: TrayButtonOutcome,
}

/// One `ToolbarWindow32` container discovered under `Shell_TrayWnd` / `NotifyIconOverflowWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayToolbarContainerDiag {
    pub hwnd: isize,
    pub container: TrayToolbarContainer,
    /// Ancestor chain (root first) of class names leading to this toolbar.
    pub ancestry: String,
    pub button_count: usize,
    pub is_wow64_host: bool,
}

/// Cross-container `(normalized_hwnd, uID)` collision resolved by
/// [`merge_toolbar_tray_items`](super::merge_toolbar_tray_items).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMergeReport {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub kept_container: TrayToolbarContainer,
    /// Containers whose duplicate records were folded into `kept_container`.
    pub absorbed_from: Vec<TrayToolbarContainer>,
    /// Container whose non-zero `hIcon` / decoded pixels / non-hidden state was preferred.
    pub preferred_source: Option<TrayToolbarContainer>,
}

/// Full read-only snapshot produced by
/// [`diagnose_toolbar_tray_buttons`](super::super::core::diagnose_toolbar_tray_buttons).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrayToolbarScanDiag {
    pub explorer_pid: Option<u32>,
    pub explorer_toolbar_pid: Option<u32>,
    pub toolbars: Vec<TrayToolbarContainerDiag>,
    pub buttons: Vec<TrayButtonDiag>,
    pub merges: Vec<TrayMergeReport>,
    pub merged: Vec<MergedToolbarTrayItem>,
    pub scan_micros: u64,
}

impl TrayToolbarScanDiag {
    /// Counts buttons by final outcome: `(kept_pinned, kept_collapsible, filtered)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut pinned = 0;
        let mut collapsible = 0;
        let mut filtered = 0;
        for b in &self.buttons {
            match b.outcome {
                TrayButtonOutcome::Kept { is_promoted: true } => pinned += 1,
                TrayButtonOutcome::Kept { is_promoted: false } => collapsible += 1,
                TrayButtonOutcome::Filtered(_) => filtered += 1,
            }
        }
        (pinned, collapsible, filtered)
    }
}

/// Source container of a Windows `ToolbarWindow32` system tray button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayToolbarContainer {
    /// Container 1: `Shell_TrayWnd` -> `TrayNotifyWnd` -> `SysPager` -> `ToolbarWindow32`
    /// (Promoted / Pinned visible tray area).
    SysPagerPromoted,
    /// Container 2: `Shell_TrayWnd` -> `TrayNotifyWnd` -> direct child `ToolbarWindow32`
    /// (System / temporary notification area sibling of `SysPager`).
    TrayNotifyDirect,
    /// Container 3: `NotifyIconOverflowWindow` -> `ToolbarWindow32` (Overflow / Hidden tray area).
    OverflowWindow,
}

impl TrayToolbarContainer {
    /// Merge priority when the same `(owner_hwnd, uID)` appears in more than one container.
    #[inline]
    pub const fn priority(self) -> u8 {
        match self {
            Self::SysPagerPromoted => 3,
            Self::TrayNotifyDirect => 2,
            Self::OverflowWindow => 1,
        }
    }

    /// Default initial pinned (`is_promoted`) assignment for newly discovered icons from this
    /// container when no registry override promotes them.
    #[inline]
    pub const fn default_is_promoted(self) -> bool {
        matches!(self, Self::SysPagerPromoted)
    }
}
