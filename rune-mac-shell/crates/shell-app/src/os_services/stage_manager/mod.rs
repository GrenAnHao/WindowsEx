//! Stage Manager (台前调度) native Windows subsystem (`crates/shell-app/src/os_services/stage_manager/`).
//!
//! Houses the 4-thread lock-free bus (`bus`), DirectComposition fullscreen overlay host (`overlay_wnd`),
//! borderless WGC `512x384` mipmap capture pool (`wgc_capture`), background STA 3-tier icon
//! `Texture2DArray` pipeline (`icon_extractor`), WAL named shared-memory watchdog (`shm_watchdog`),
//! zero-flicker proxy handoff (`cloak`), 7-layer window filter (`filter`), WinEvent pump
//! (`winevent_pump`), multi-monitor mirroring topology (`topology`), low-level mouse seam barrier
//! (`mouse_hook`), and the `MsgWaitForMultipleObjectsEx` orchestrator service (`service`).

pub mod bus;
pub mod cloak;
pub mod drag_freeze;
mod drag_overlay;
pub mod filter;
mod flight_ctrl;
mod flight_launch;
pub mod flight_wnd;
pub mod icon_extractor;
pub mod mouse_hook;
mod overlay_scene;
pub mod overlay_shaders;
pub mod overlay_wnd;
pub mod process_watch;
pub mod service;
mod service_events;
mod service_render;
mod service_sidebar_input;
pub mod shm_watchdog;
mod sidebar_fan;
pub mod topology;
pub mod wgc_capture;
pub mod winevent_pump;

#[cfg(test)]
mod tests;
