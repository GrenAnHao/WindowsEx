use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::core::HSTRING;

use crate::icons::{IconRgba, StraightIconRgba};
use crate::{Result, ShellWin32Error};

use super::cache_key::IconCacheKey;

/// 8-byte binary header magic identifying a `rune-mac-shell` straight-alpha icon cache file.
pub const ICON_CACHE_MAGIC: [u8; 8] = *b"RNICON01";
/// Binary cache schema version (bump whenever header layout or normalization changes).
pub const ICON_CACHE_VERSION: u32 = 5;
/// Fixed header size in bytes: `magic(8) + version(4) + width(4) + height(4)`.
pub const ICON_CACHE_HEADER_BYTES: usize = 20;
/// Maximum accepted cached icon dimension per side (defensive sanity bound against corrupt files).
const MAX_CACHED_ICON_DIM: u32 = 1024;

pub(super) static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Binary Straight-Alpha RGBA8 Disk Cache (`DiskIconCache`)
// ---------------------------------------------------------------------------

/// Flat binary disk cache storing already-normalized straight-alpha RGBA8 icons under
/// `%LOCALAPPDATA%\rune-mac-shell\icon_cache\`.
#[derive(Debug, Clone)]
pub struct DiskIconCache {
    dir: PathBuf,
}

impl DiskIconCache {
    /// Returns the default cache directory `%LOCALAPPDATA%\rune-mac-shell\icon_cache`.
    pub fn default_dir() -> Option<PathBuf> {
        let local_appdata = std::env::var_os("LOCALAPPDATA")?;
        if local_appdata.is_empty() {
            return None;
        }
        Some(
            PathBuf::from(local_appdata)
                .join("rune-mac-shell")
                .join("icon_cache"),
        )
    }

    /// Opens the default cache directory without touching the filesystem eagerly.
    pub fn open_default() -> Option<Self> {
        Self::default_dir().map(Self::new)
    }

    /// Creates a [`DiskIconCache`] rooted at `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Returns the root cache directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the binary file path for `key` (`<dir>/<hex32>.rgba`).
    pub fn entry_path(&self, key: IconCacheKey) -> PathBuf {
        self.dir.join(format!("{}.rgba", key.to_hex_string()))
    }

    /// Reads an already-normalized straight-alpha RGBA8 icon directly from disk with zero PNG
    /// decoding, zero COM, and zero extra pixel-buffer copy.
    ///
    /// Returns `None` on cache miss or corrupted/incompatible cache entries.
    pub fn read_straight(&self, key: IconCacheKey) -> Option<StraightIconRgba> {
        let path = self.entry_path(key);
        let mut file = File::open(&path).ok()?;

        let mut header = [0u8; ICON_CACHE_HEADER_BYTES];
        file.read_exact(&mut header).ok()?;
        if header[0..8] != ICON_CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        if version != ICON_CACHE_VERSION {
            return None;
        }
        let width = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
        let height = u32::from_le_bytes([header[16], header[17], header[18], header[19]]);
        if width == 0
            || height == 0
            || width > MAX_CACHED_ICON_DIM
            || height > MAX_CACHED_ICON_DIM
        {
            return None;
        }

        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let mut pixels = vec![0u8; byte_len];
        file.read_exact(&mut pixels).ok()?;

        // Reject files with unexpected trailing bytes.
        let mut extra = [0u8; 1];
        if file.read(&mut extra).ok()? != 0 {
            return None;
        }

        Some(StraightIconRgba {
            width,
            height,
            pixels,
        })
    }

    /// Atomically persists an already-normalized straight-alpha RGBA8 icon into the binary cache
    /// via a sibling temp file + `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
    pub fn write_straight(&self, key: IconCacheKey, icon: &StraightIconRgba) -> Result<()> {
        let expected = (icon.width as usize)
            .checked_mul(icon.height as usize)
            .and_then(|n| n.checked_mul(4));
        if icon.width == 0
            || icon.height == 0
            || icon.width > MAX_CACHED_ICON_DIM
            || icon.height > MAX_CACHED_ICON_DIM
            || expected != Some(icon.pixels.len())
        {
            return Err(ShellWin32Error::InvalidState(format!(
                "invalid icon dimensions for disk cache: {}x{} ({} bytes)",
                icon.width,
                icon.height,
                icon.pixels.len()
            )));
        }

        fs::create_dir_all(&self.dir).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create icon cache dir {}: {e}",
                self.dir.display()
            ))
        })?;

        let dst_path = self.entry_path(key);
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.dir.join(format!(
            "{}.tmp.{}.{seq}",
            key.to_hex_string(),
            std::process::id()
        ));

        let mut header = [0u8; ICON_CACHE_HEADER_BYTES];
        header[0..8].copy_from_slice(&ICON_CACHE_MAGIC);
        header[8..12].copy_from_slice(&ICON_CACHE_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&icon.width.to_le_bytes());
        header[16..20].copy_from_slice(&icon.height.to_le_bytes());

        let write_result = (|| -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&header)?;
            file.write_all(&icon.pixels)?;
            Ok(())
        })();
        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ShellWin32Error::InvalidState(format!(
                "write icon cache temp {}: {e}",
                tmp_path.display()
            )));
        }

        let wide_src = HSTRING::from(tmp_path.as_os_str());
        let wide_dst = HSTRING::from(dst_path.as_os_str());
        if let Err(e) = unsafe { MoveFileExW(&wide_src, &wide_dst, MOVEFILE_REPLACE_EXISTING) } {
            let _ = fs::remove_file(&tmp_path);
            return Err(ShellWin32Error::win32("MoveFileExW(icon_cache)", e));
        }

        Ok(())
    }

    /// Converts a premultiplied [`IconRgba`] to straight-alpha RGBA8 and atomically persists it.
    pub fn write_premultiplied(&self, key: IconCacheKey, icon: &IconRgba) -> Result<()> {
        let straight = StraightIconRgba::from_premultiplied(icon);
        self.write_straight(key, &straight)
    }

    /// Deletes a cached icon entry if present.
    pub fn remove(&self, key: IconCacheKey) {
        let _ = fs::remove_file(self.entry_path(key));
    }
}
