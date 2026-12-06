//! Motion Lab 1x interactive stage, 4x nearest-texel loupe, and lower analyzer split.

mod analyzer;
mod drag;
mod specimen_widgets;
mod upper_stage;

pub(super) use analyzer::build_lower_analyzer_split;
pub(super) use upper_stage::build_upper_stage_split;
