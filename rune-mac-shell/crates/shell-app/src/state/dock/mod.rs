//! Dock state, hit-testing, press-snapshot click semantics, drag/reorder/unpin, recents
//! composition, icon overrides, attention peeks, and live badge annotations.

mod attention;
mod badges;
mod click_input;
mod drag_and_pins;
mod hit_test;
mod items_sync;
mod preferences;
mod recents;

pub use attention::{
    FLASH_ATTENTION_DEBOUNCE_MS, FLASH_ATTENTION_PEEK_MS, should_trigger_drop_launch_bounce,
};
pub use badges::compute_wallpaper_bottom_strip_luma;
pub use click_input::{
    DOCK_PRESS_RELEASE_GRACE, DOCK_PRESS_SNAPSHOT_MAX_AGE, DockPressSnapshot, DockWindowSeqTracker,
};
pub use drag_and_pins::{make_apps_launcher_pin, sync_apps_launcher_pin};
pub(super) use hit_test::{DOCK_POPOVER_OPEN_GLOBAL, DockLiveHitSnapshot};
#[cfg(test)]
pub(super) use hit_test::resolve_dock_slot_index_for_target;
pub use hit_test::{
    DockSlotHit, compute_expanded_dock_keep_open_rect_px, is_dock_popover_open_global,
};
