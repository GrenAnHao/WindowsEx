//! Multi-monitor topology, per-monitor work-area setup, fullscreen/window-mode tracking,
//! secondary MenuBar fan-out, and topmost Z-order coalescing.

mod menubar_fanout;
mod topology;
mod workarea;
mod z_order;

pub(super) use workarea::WorkAreaTopologySig;
pub use z_order::{
    TOPMOST_REASSERT_COALESCE_MS, TopmostReassertCoalescer, evaluate_coalesced_topmost_with,
};
