//! Decoupled UI state, callback channels, and live spring motion tracks for Dock and MenuBar.

mod common;
mod dock;
mod dock_motion;
mod menubar;
mod tray;

pub use common::{
    MENUBAR_LIGHT_LUMA_HIGH, MENUBAR_LIGHT_LUMA_LOW, load_straight_rgba,
    next_dark_running_dots_for_luma, next_light_wallpaper_top_for_luma,
    pad_straight_rgba_to_square,
};
pub use dock::{
    AppClickCallback, AppSecondaryClickCallback, DockAnimationActiveCallback, DockBoundsCallback,
    DockBoundsDip, DockCallbacks, DockDragCaptureCallback, DockDragOutcome, DockDragPhase,
    DockDragState, DockFrameTickResult, DockItemState, DockPinReorderCallback,
    DockPinUnpinCallback, DockState, DownloadsStackClickCallback, DownloadsStackViewState,
    RecycleBinClickCallback, RecycleBinViewState, is_virtual_apps_launcher_id,
};
#[allow(unused_imports)]
pub(crate) use dock::{BounceState, DockMotionSlot, DockSlotLayout};
pub use dock_motion::{dock_poll, dock_poll_with_cursor};
pub use menubar::{
    MenuActionCallback, MenuBarBackdropMode, MenuBarCallbacks, MenuBarNetworkIconState,
    MenuBarState, MenuBarTriggerAnchors, NetworkHoverCallback, PopoverTriggerCallback,
    TrayClickCallback, TrayDragCaptureCallback, TrayExpandCallback, TrayHoverCallback,
    TrayPointerMoveCallback, TrayRectCallback, TrayReorderCallback, TrayTooltipHardHideCallback,
    VolumeScrollCallback, menubar_poll, resolve_menubar_network_icon,
};
pub use tray::{
    BLANK_FRAME_HASH, MenuBarPopoverTrigger, MenuBarTriggerKind, ShellAction, TrayClickEvent,
    TrayIconViewItem, TrayPixelCache, TrayRuntimeKey, TraySlotCacheKey, VolumeHudState,
};

#[cfg(test)]
mod tests;
