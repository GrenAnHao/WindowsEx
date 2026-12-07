//! `Alt + Space` macOS Spotlight Search window controller: multi-monitor trigger resolution
//! (explicit MenuBar `HMONITOR` or live cursor `MonitorFromPoint(GetCursorPos())` with
//! foreground-window fallback), negative-coordinate & mixed-DPI adaptive centering, seamless
//! cross-monitor relocation vs same-monitor toggle close, lock-free atomic `SetWindowPos`,
//! `FocusDismissSubclass` auto-dismiss on `WA_INACTIVE`, dynamic height resize synced with
//! `BackdropStyle::popover()` `HostBackdropController`, live calculator, bilingual commands,
//! and result/command execution.

mod placement {
    include!("spotlight/placement.rs");
}
mod window_plan {
    include!("spotlight/window_plan.rs");
}
mod controller {
    include!("spotlight/controller.rs");
}
mod session {
    include!("spotlight/session.rs");
}
mod search {
    include!("spotlight/search.rs");
}

#[allow(unused_imports)]
pub use controller::SpotlightController;
#[allow(unused_imports)]
pub use placement::{
    SpotlightPlacementPx, SpotlightTriggerAction, compute_spotlight_placement_for_monitor,
    decide_spotlight_trigger_action, exact_spotlight_height_dip,
    resolve_spotlight_target_monitor, resolve_spotlight_target_monitor_with_fallback,
};
#[allow(unused_imports)]
pub use search::build_spotlight_callbacks;

#[cfg(test)]
mod tests {
    include!("spotlight/tests.rs");
}
