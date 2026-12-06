//! Cross-reboot tray icon identity (`TrayStableKey`), dual-zone partitioning, JSON codec, and
//! atomic `tray_layout.json` persistence, split by responsibility.
//!
//! - [`keys`]: [`TrayStableKey`], `TrayIconEntry` identity helpers, and config/partition types.
//! - [`partition`]: dual-zone partitioning, Windows sync, drag reorder, and zone-list commits.
//! - [`codec`]: `tray_layout.json` default path, JSON serializer, and zero-dep JSON parser.
//! - [`persistence`]: atomic file I/O, serialized background async writer, and [`TrayLayoutStore`].

mod codec;
mod keys;
mod partition;
mod persistence;

pub use codec::{decode_tray_layout_json, default_tray_layout_path, encode_tray_layout_json};
pub use keys::{
    TrayDragCommitResult, TrayLayoutConfig, TrayLayoutPartition, TrayStableKey, TrayZone,
};
pub use partition::{
    apply_tray_drag_reorder, apply_tray_zone_lists, partition_tray_icons,
    sync_tray_layout_with_windows,
};
pub use persistence::{
    TrayLayoutStore, flush_pending_tray_layout_writes, load_tray_layout,
    load_tray_layout_from_path, save_tray_layout_async, save_tray_layout_atomic,
    save_tray_layout_to_path_async,
};
