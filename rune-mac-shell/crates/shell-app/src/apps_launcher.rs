//! Floating frosted-glass Dock Apps Launcher controller (`"apps_launcher"` Rune window):
//! focus-acquiring show/hide with `.windowless().release_gpu_when_closed()` (0 VRAM & 0 FPS when
//! closed), `FocusDismissSubclass` auto-dismiss on `WA_INACTIVE`, shared `SpotlightIndexer` zero-
//! rescan catalog + Pinyin search (non-empty query overrides category chips), bounded background
//! icon hydration, `AppsRecentStore` launch history (`<= 6` MRU), and live Pin/Unpin sync.

mod catalog {
    include!("apps_launcher/catalog.rs");
}
mod controller {
    include!("apps_launcher/controller.rs");
}
mod hydration {
    include!("apps_launcher/hydration.rs");
}
mod prewarm {
    include!("apps_launcher/prewarm.rs");
}
mod window {
    include!("apps_launcher/window.rs");
}

#[allow(unused_imports)]
pub use catalog::{
    filter_apps_for_launcher, map_ui_category, map_win32_category, resolve_pinned_launcher_item_ids,
};
#[allow(unused_imports)]
pub use controller::{AppsLauncherController, build_apps_launcher_callbacks};
#[allow(unused_imports)]
pub(crate) use prewarm::{
    prewarm_discovered_uwp_launcher_icons, spawn_startup_launcher_icon_prewarm,
};
#[allow(unused_imports)]
pub use window::compute_apps_launcher_card_rect_px;
#[allow(unused_imports)]
pub(crate) use window::note_apps_launcher_frame_drawn;

#[cfg(test)]
use catalog::clear_closed_launcher_state;
#[cfg(test)]
use hydration::{
    LauncherIconMiss, pick_next_hydration_index, pick_next_hydration_index_with_window,
    take_hydration_wave, take_priority_hydration_items,
};
#[cfg(test)]
use prewarm::{collect_prewarm_plan, prewarm_launcher_plan_blocking};

#[cfg(test)]
mod tests {
    include!("apps_launcher/tests.rs");
}
