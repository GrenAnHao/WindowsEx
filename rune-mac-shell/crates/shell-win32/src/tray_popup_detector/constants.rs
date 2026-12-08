use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_MENUPOPUPSTART, WS_CAPTION,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_THICKFRAME,
};

/// Minimum width & height (exclusive, in physical pixels) for a visible top-level window to be
/// treated as a real external tray popup rather than a `0x0` / `1x1` plumbing helper window.
pub const EXTERNAL_POPUP_MIN_EXTENT_PX: i32 = 8;
/// Maximum distance (in DIP) from a relocated/resized baseline window's top edge or center to the
/// hovered tray icon or cursor for Condition B detection.
pub const EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP: f32 = 240.0;
/// Maximum vertical offset below `menubar_rect.bottom` (in DIP) for Condition C re-entry detection
/// of an already-expanded non-taskbar flyout or `#32768` menu.
pub const EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP: f32 = 180.0;
/// Upward tolerance above `menubar_rect.top` (in DIP) for Condition C re-entry detection.
pub const EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP: f32 = 8.0;

/// Throttle interval (ms) for repeated in-icon `WM_MOUSEMOVE` micro-movements (never applied to
/// the `t = 0 ms` entry move).
pub const TRAY_HOVER_MOVE_THROTTLE_MS: u64 = 35;
/// Delay (ms) before emitting `NIN_POPUPOPEN` (`0x0406`) to a `NOTIFYICON_VERSION_4` tray icon.
pub const TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS: u64 = 200;
/// Cold-entry delay (ms) before showing the shell's built-in tray tooltip (deliberately 150 ms
/// later than Windows' default 400 ms hover timer so native app flyouts win first).
pub const TRAY_TOOLTIP_COLD_DELAY_MS: u64 = 550;
/// Reset delay (ms) when sliding horizontally across adjacent tray icons (forbids 0 ms Scrub).
pub const TRAY_TOOLTIP_SWITCH_DELAY_MS: u64 = 480;
/// Extended fallback delay (ms) for tray icons previously observed to spawn custom hover flyouts.
pub const TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS: u64 = 750;
/// Grace window (ms) after leaving an icon within which entering a different tray icon still
/// counts as an adjacent horizontal slide across inter-icon padding.
pub(super) const ADJACENT_ICON_SLIDE_WINDOW_MS: u64 = 150;

/// Win32 `EVENT_OBJECT_SHOW` (`0x8002`) constant for pure protocol tests and callers.
pub const WINEVENT_OBJECT_SHOW: u32 = 0x8002;
/// Win32 `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`) constant for pure protocol tests and callers.
pub const WINEVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
/// Win32 `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`) constant for pure protocol tests and callers.
pub const WINEVENT_SYSTEM_MENUPOPUPSTART: u32 = 0x0006;

/// Win32 `WS_POPUP` bit (`0x8000_0000`).
pub const TRAY_POPUP_WS_POPUP: u32 = 0x8000_0000;
/// Win32 `WS_CAPTION | WS_THICKFRAME` bits (`0x00C4_0000`) indicating a decorated/resizable frame.
pub const TRAY_POPUP_WS_CAPTION_OR_THICKFRAME: u32 = 0x00C4_0000;
/// Win32 `WS_EX_TOOLWINDOW` bit (`0x0000_0080`).
pub const TRAY_POPUP_WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
/// Win32 `WS_EX_APPWINDOW` bit (`0x0004_0000`).
pub const TRAY_POPUP_WS_EX_APPWINDOW: u32 = 0x0004_0000;
/// Win32 `WS_EX_NOACTIVATE` bit (`0x0800_0000`).
pub const TRAY_POPUP_WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const _: () = {
    assert!(WINEVENT_OBJECT_SHOW == EVENT_OBJECT_SHOW);
    assert!(WINEVENT_OBJECT_LOCATIONCHANGE == EVENT_OBJECT_LOCATIONCHANGE);
    assert!(WINEVENT_SYSTEM_MENUPOPUPSTART == EVENT_SYSTEM_MENUPOPUPSTART);
    assert!(TRAY_POPUP_WS_POPUP == WS_POPUP.0);
    assert!(TRAY_POPUP_WS_CAPTION_OR_THICKFRAME == (WS_CAPTION.0 | WS_THICKFRAME.0));
    assert!(TRAY_POPUP_WS_EX_TOOLWINDOW == WS_EX_TOOLWINDOW.0);
    assert!(TRAY_POPUP_WS_EX_APPWINDOW == WS_EX_APPWINDOW.0);
    assert!(TRAY_POPUP_WS_EX_NOACTIVATE == WS_EX_NOACTIVATE.0);
};
