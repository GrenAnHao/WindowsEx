//! All 10 component gallery and Motion Lab pages in `macos-kit-studio`.

pub mod buttons;
pub mod containers;
pub mod foundations;
pub mod inputs;
pub mod motion_lab;
pub mod overlays;
pub mod overview;
pub mod progress;
pub mod sliders;
pub mod toggles;

use rune::El;

use crate::state::{StudioPageId, StudioState};

/// Dispatches `state.active_page` to its page builder and populates floating `overlay_layer`
/// entries (dropdown popup menus, color pickers, and stage-anchored overlays).
pub fn render_page(state: &StudioState, overlay_layer: &mut Vec<El>) -> El {
    let page = match state.active_page {
        StudioPageId::Overview => overview::build(state),
        StudioPageId::Foundations => foundations::build(state),
        StudioPageId::Buttons => buttons::build(state),
        StudioPageId::Toggles => toggles::build(state),
        StudioPageId::Sliders => sliders::build(state),
        StudioPageId::Inputs => inputs::build(state, overlay_layer),
        StudioPageId::Progress => progress::build(state),
        StudioPageId::Containers => containers::build(state),
        StudioPageId::Overlays => overlays::build(state, overlay_layer),
        StudioPageId::MotionLab => motion_lab::build(state, overlay_layer),
    };

    if state.active_page == StudioPageId::Overlays {
        overlays::push_stage_overlays(state, overlay_layer);
    }

    page
}
