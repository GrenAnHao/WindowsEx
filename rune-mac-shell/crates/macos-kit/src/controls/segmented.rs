//! macOS 27.0.2 `MacSegmentedControl` (`Selectable` & `Action` modes).
//!
//! Features:
//! - Full-height flush system-accent selection capsule across BOTH `ContentArea` (`Accents/Blue`)
//!   and `OverGlass` (`Accents - Vibrant/Blue` + crisp white text, zero inset, zero drop shadow;
//!   `T3-P0-05`).
//! - Translucent Light track (`#000@0.02 + #000@0.08`, removing opaque `#E5E5EA`; `T3-P0-06`).
//! - Inactive window selected segment renders a full-height shadowless `0.10` fill (`T3-P1-07`).
//! - Selected segment label weight `500.0`, unselected labels directly use `palette.label_primary`
//!   (no secondary alpha multiply; `T3-P2-01`), and `1.0pt @ 0.25` `_Separator` dividers auto-fade
//!   in `120ms` when adjacent to selected, hovered, or scrubbed segments (`interactions.md` §1.4).
//! - Shared roaming indicator + Press & Scrub `MagnifyLens` state machine
//!   ([`MacSegmentedScrubState`]) with asymptotic rubber-band overscroll (`interactions.md` §1.4).

mod control;
mod layout_cache;
mod render;
mod scrub;

#[cfg(test)]
mod tests;

pub use control::{MacSegment, MacSegmentedControl};
pub use layout_cache::{
    SEGMENTED_SEPARATOR_FADE_SECS, SegmentBox, SegmentedLayoutCache, SegmentedMode,
    SegmentedStyle, estimate_segment_label_width_dip,
};
pub use scrub::MacSegmentedScrubState;

use layout_cache::{SegmentedSeparatorTracker, cached_seg_tracker};
use scrub::{SegScrubEnv, step_segmented_scrub_live};
