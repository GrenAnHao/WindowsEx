//! Shared reactive state, CLI-compatible enums, and animation polling for `macos-kit-studio`.

mod focus;
mod model;
mod navigation;
mod optical_lab;
mod overlays;
mod poll;
mod types;

pub use model::StudioState;
pub use types::{
    CompareMode, OverlayKind, STUDIO_SIDEBAR_WIDTH_DIP, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop,
    StudioPageId, TIME_SCALE_PRESETS,
};
