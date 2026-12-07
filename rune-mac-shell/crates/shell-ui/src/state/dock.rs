mod auto_hide_and_migration;
mod bounds_and_tooltip;
mod items_sync;
mod slots_and_config;
mod types;

/// Hysteresis margin (DIPs) preventing Dock hover slot flicker in the gap between neighbor icons.
pub(super) const DOCK_HOVER_SWITCH_HYSTERESIS_DIP: f32 = 3.0;

/// Soft indicator dot opacity (`0.55`) shown under pinned Dock icons whose process is alive
/// only in the system tray / background with 0 visible or minimized desktop windows.
pub const DOCK_BACKGROUND_RESIDENT_DOT_ALPHA: f32 = 0.55;

pub(super) const DOCK_MIGRATE_RETRACT_BASE_SPRING: rune::Spring = rune::Spring::new(0.095, 0.0);
pub(super) const DOCK_MIGRATE_PRESENT_BASE_SPRING: rune::Spring = rune::Spring::new(0.21, 0.14);

pub use types::{
    AppClickCallback, AppSecondaryClickCallback, DockAnimationActiveCallback, DockBoundsCallback,
    DockBoundsDip, DockCallbacks, DockDragCaptureCallback, DockDragOutcome, DockDragPhase,
    DockDragState, DockFrameTickResult, DockItemState, DockPinDragInCallback,
    DockPinReorderCallback, DockPinUnpinCallback, DockState, DownloadsStackClickCallback,
    DownloadsStackViewState, RecycleBinClickCallback, RecycleBinViewState,
    is_virtual_apps_launcher_id,
};
pub(crate) use types::{BounceState, DockMotionSlot, DockSlotLayout};
