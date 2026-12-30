//! Tiered icon texture cache (`UiIconStore`), LRU caches, and UWP app catalog merging.

mod dock_icons;
mod launch_planner;
mod launcher_icons;
mod lru;
mod special_icons;
mod spotlight_icons;
mod store;
mod tray_icons;
mod uwp_catalog;

pub use launch_planner::{
    AppLaunchPlan, decide_app_launch_plan, is_virtual_uwp_launch_path, launch_app_entry_async,
    resolve_uwp_aumid, should_load_uwp_logo_on_mta,
};
#[allow(unused_imports)]
pub use launcher_icons::LAUNCHER_ICON_TARGET_PX;
#[cfg(test)]
pub(super) use lru::{APPS_LAUNCHER_ICON_CACHE_CAPACITY, LauncherIconLru, SpotlightIconLru};
pub use lru::SPOTLIGHT_ICON_LRU_CAPACITY;
#[allow(unused_imports)]
pub use store::{LauncherHydrationToken, UiIconStore};
pub use uwp_catalog::merge_shortcut_and_uwp_entries;
