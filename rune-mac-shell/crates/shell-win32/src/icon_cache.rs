//! Two-tier ultra-fast Dock icon binary disk cache (`%LOCALAPPDATA%\rune-mac-shell\icon_cache\`)
//! and asynchronous STA COM background icon loader (`AsyncDockIconLoader`).
//!
//! ## Architecture
//! - **Tier 1 (Warm Binary Cache, `< 15 ms` total for all Dock icons):**
//!   Stores a 20-byte header (`magic: "RNICON01"`, `version: u32`, `width: u32`, `height: u32`)
//!   followed immediately by already-normalized **straight-alpha RGBA8** pixels keyed by a 128-bit
//!   fast hash of normalized source path(s) + file modified time (`mtime`) + file size + icon
//!   variant flags (`target_px`, `icon_tiles`). Warm reads require **zero** PNG decoding, **zero**
//!   COM, **zero** GDI, and **zero** unpremultiply passes.
//! - **Tier 2 (Cold Miss -> Instant Frame-0 Placeholder + STA Background Extraction):**
//!   On any disk cache miss, `AsyncDockIconLoader` immediately returns a cached built-in procedural
//!   macOS squircle placeholder (`< 0.1 ms`) and enqueues extraction onto a dedicated STA COM
//!   worker thread (`IShellItemImageFactory` / `SHGetFileInfoW` + `normalize_icon_to_square` +
//!   optional `apply_squircle_tile`), atomically persists the normalized straight-alpha RGBA8 into
//!   `icon_cache`, and publishes the ready icon over a bounded `mpsc` channel for live UI hot-swap.

mod async_loader;
mod cache_key;
mod disk_cache;

#[cfg(test)]
mod tests;

pub use async_loader::{AsyncDockIconLoader, DockIconLookup, DockIconReady, DockIconReadyKind};
pub use cache_key::IconCacheKey;
pub use disk_cache::{
    DiskIconCache, ICON_CACHE_HEADER_BYTES, ICON_CACHE_MAGIC, ICON_CACHE_VERSION,
};

#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::thread;

#[cfg(test)]
use crate::dock_store::APPS_LAUNCHER_APP_ID;
#[cfg(test)]
use crate::icons::StraightIconRgba;
#[cfg(test)]
use crate::window_tracker::DockAppEntry;
#[cfg(test)]
use disk_cache::TEMP_FILE_COUNTER;
