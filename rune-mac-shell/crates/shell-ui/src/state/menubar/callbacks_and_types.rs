use std::sync::Arc;

use crate::tray_strip::TrayReorderCommit;

use super::super::tray::{MenuBarPopoverTrigger, TrayClickEvent};

/// Legacy callback invoked for MenuBar actions (shell menu, volume, clock).
pub type MenuActionCallback = Arc<dyn Fn() + Send + Sync>;
/// Callback invoked when a MenuBar trigger opens or toggles a popover.
pub type PopoverTriggerCallback = Arc<dyn Fn(MenuBarPopoverTrigger) + Send + Sync>;
/// Callback invoked when a live System Tray icon is clicked, double-clicked, or right-clicked.
pub type TrayClickCallback = Arc<dyn Fn(&str, TrayClickEvent) + Send + Sync>;
/// Callback invoked when the pointer enters or leaves a live System Tray icon.
/// `Some((tray_id, tooltip, anchor_x_dip))` on enter, `None` on leave.
pub type TrayHoverCallback = Arc<dyn Fn(Option<(&str, &str, f32)>) + Send + Sync>;
/// Callback invoked immediately on live pointer entry/motion (`Some((tray_id, anchor_x_dip))`)
/// and tray-zone exit (`None`) so native `WM_MOUSEMOVE` streams reach third-party tray apps
/// without waiting for tooltip dwell.
pub type TrayPointerMoveCallback = Arc<dyn Fn(Option<(&str, f32)>) + Send + Sync>;
/// Callback invoked when the user scrolls the mouse wheel over the MenuBar volume control (`±4`).
pub type VolumeScrollCallback = Arc<dyn Fn(i8) + Send + Sync>;

/// Layout rect callback for MenuBar tray items (`Some(id)`) and overflow chevron (`None`),
/// reporting MenuBar-local logical DIP `[x, y, w, h]`.
pub type TrayRectCallback = Arc<dyn Fn(Option<&str>, [f32; 4]) + Send + Sync>;
/// Callback invoked on pointer-up when a tray drag reorders items or crosses the `│` divider.
pub type TrayReorderCallback = Arc<dyn Fn(&TrayReorderCommit) + Send + Sync>;
/// Callback invoked when the user explicitly toggles the tray strip expand/collapse button.
pub type TrayExpandCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked when tray drag activates (`true` -> engage `SetCapture`) or ends/cancels (`false`).
pub type TrayDragCaptureCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked when the built-in tray tooltip must be hard-hidden in `0 ms` on the current
/// frame (cross-icon slide, external popup/menu preemption, or mouse button down), bypassing any
/// close fade-out animation.
pub type TrayTooltipHardHideCallback = Arc<dyn Fn() + Send + Sync>;

/// Action callbacks fired by [`menubar_view`](crate::menubar_view).
#[derive(Clone, Default)]
pub struct MenuBarCallbacks {
    /// Phase 2 unified popover trigger callback carrying exact `anchor_x_dip`.
    pub on_popover_trigger: Option<PopoverTriggerCallback>,
    /// macOS Hover-to-Switch callback fired when hovering a different MenuBar trigger while a
    /// MenuBar menu or Control Center popover is already open.
    pub on_popover_hover: Option<PopoverTriggerCallback>,
    /// Phase 2 System Tray click / double-click / right-click forwarding callback.
    pub on_tray_click: Option<TrayClickCallback>,
    /// System Tray hover callback (`Some((id, tooltip, anchor_x_dip))` on dwell expiry, `None` on
    /// normal zone-exit hide) driving lightweight built-in tooltip bubbles.
    pub on_tray_hover: Option<TrayHoverCallback>,
    /// Optional `0 ms` hard-hide callback for built-in tray tooltips (invoked on cross-icon slide,
    /// mouse button press, or external flyout preemption). When unset, falls back to
    /// `on_tray_hover(None)` so existing callers/tests still observe dismissal.
    pub on_tray_tooltip_hard_hide: Option<TrayTooltipHardHideCallback>,
    /// Live System Tray pointer entry/motion (`Some((id, anchor_x_dip))`) and zone-leave (`None`)
    /// callback driving immediate throttled `WM_MOUSEMOVE` streams for custom app hover flyouts.
    pub on_tray_pointer_move: Option<TrayPointerMoveCallback>,
    /// Layout rect callback for live tray icons (`Some(id)`) and chevron (`None`), in MenuBar DIPs.
    pub on_tray_rect: Option<TrayRectCallback>,
    /// Callback invoked on drag drop when tray icon order or `Collapsible <-> Pinned` zone changes.
    pub on_tray_reorder: Option<TrayReorderCallback>,
    /// Callback invoked when the user explicitly toggles the tray strip expand/collapse state.
    pub on_tray_expand_changed: Option<TrayExpandCallback>,
    /// Callback invoked when tray pointer movement crosses `4.0 DIP` (`true` -> acquire capture)
    /// or finishes/cancels (`false` -> release capture).
    pub on_tray_drag_capture_changed: Option<TrayDragCaptureCallback>,
    /// Phase 2 mouse-wheel scroll callback on the volume indicator (`+4` or `-4`).
    pub on_volume_scroll: Option<VolumeScrollCallback>,
    /// Callback fired when `Alt + Click` on the MenuBar Clock toggles Do Not Disturb.
    pub on_clock_alt_click: Option<MenuActionCallback>,
    /// Callback fired when Do Not Disturb state toggles from MenuBar Clock.
    pub on_toggle_dnd: Option<MenuActionCallback>,
    /// Callback fired when hovering (`Some((tooltip, anchor_x_dip))`) or leaving (`None`)
    /// the MenuBar external Network status icon while no MenuBar popover is open.
    pub on_network_hover: Option<NetworkHoverCallback>,
    /// Legacy Phase 1 callback fired on Apple/Shell menu press (if set).
    pub on_shell_menu_click: Option<MenuActionCallback>,
    /// Legacy Phase 1 callback fired on volume press (if set).
    pub on_volume_click: Option<MenuActionCallback>,
    /// Legacy Phase 1 callback fired on clock press (if set).
    pub on_clock_click: Option<MenuActionCallback>,
}

/// Callback fired when the pointer hovers (`Some((summary_tooltip, anchor_x_dip))`) or leaves
/// (`None`) the MenuBar external Network status icon while idle.
pub type NetworkHoverCallback = Arc<dyn Fn(Option<(&str, f32)>) + Send + Sync>;

/// Cached layout-measured horizontal anchor centers for MenuBar popover triggers (in DIPs).
#[derive(Clone, Copy, Debug)]
pub struct MenuBarTriggerAnchors {
    pub apple_x: f32,
    pub window_x: f32,
    pub workspace_x: f32,
    pub widgets_x: f32,
    pub settings_x: f32,
    pub volume_x: f32,
    pub mem_x: f32,
    pub network_x: f32,
    pub battery_x: f32,
    pub control_center_x: f32,
    pub clock_x: f32,
}

impl Default for MenuBarTriggerAnchors {
    fn default() -> Self {
        Self {
            apple_x: 20.0,
            window_x: 132.0,
            workspace_x: 204.0,
            widgets_x: 268.0,
            settings_x: 324.0,
            volume_x: 1120.0,
            mem_x: 1190.0,
            network_x: 1218.0,
            battery_x: 1282.0,
            control_center_x: 1248.0,
            clock_x: 1360.0,
        }
    }
}

/// MenuBar backdrop presentation mode matching macOS Tahoe transparent wallpaper mode vs.
/// classic frosted bar when maximized windows touch the top strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuBarBackdropMode {
    #[default]
    TahoeTransparent,
    FrostedBar,
}

/// Top MenuBar dual-stack network status icon state.
///
/// Priority order:
/// 1. Wi-Fi connected -> signal-bar Wi-Fi arcs (`Wifi { bars: 1..=3 }`)
/// 2. Wired Ethernet connected (and Wi-Fi not connected) -> Ethernet RJ45 jack (`Ethernet`)
/// 3. Neither connected -> disconnected/slashed indicator (`Disconnected`)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuBarNetworkIconState {
    Wifi { bars: u8 },
    Ethernet,
    #[default]
    Disconnected,
}

/// Pure resolver mapping independent Wi-Fi and Wired Ethernet connectivity into the top MenuBar
/// dual-stack network icon state.
#[inline]
pub fn resolve_menubar_network_icon(
    wifi_connected: bool,
    wifi_signal_bars: Option<u8>,
    ethernet_connected: bool,
) -> MenuBarNetworkIconState {
    if wifi_connected {
        MenuBarNetworkIconState::Wifi {
            bars: wifi_signal_bars.unwrap_or(3).clamp(1, 3),
        }
    } else if ethernet_connected {
        MenuBarNetworkIconState::Ethernet
    } else {
        MenuBarNetworkIconState::Disconnected
    }
}
