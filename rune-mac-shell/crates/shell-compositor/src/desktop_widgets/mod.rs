//! Desktop Widget overlay compositor controller (wallpaper-aware bottom Z-order,
//! dynamic `WS_EX_LAYERED | WS_EX_TRANSPARENT` cross-process click-through + `HTTRANSPARENT`,
//! `MA_NOACTIVATE` focus preservation, async `PostMessageW` UI-thread surface dispatch,
//! and pooled DirectComposition `HostBackdrop` clips).

mod controller;
mod wake;
mod zorder;

#[cfg(test)]
mod tests;

pub use controller::{
    DesktopWidgetsSurfaceController, configure_desktop_widgets_window,
    widget_backdrop_specs_to_regions, widget_hit_rects_dip_to_px,
};
pub use wake::{
    DesktopWidgetsSurfaceTarget, DesktopWidgetsSurfaceWakeHandle, WM_APP_DESKTOP_WIDGETS_SYNC,
    post_desktop_widgets_zorder_sync,
};
pub use zorder::{
    DesktopWidgetsZOrderPlan, TopLevelZEntry, compute_desktop_widgets_zorder_plan,
    is_desktop_widgets_buried_or_hidden,
};
