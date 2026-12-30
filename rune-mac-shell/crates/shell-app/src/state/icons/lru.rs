//! Bounded LRU icon caches for Spotlight results and Apps Launcher tiles.

use std::collections::HashMap;
use std::sync::Arc;

use rune::Pixels;
use shell_ui::MipmapIconPayload;

/// Maximum number of lazy `64x64` Spotlight result icon textures retained in the LRU cache.
pub const SPOTLIGHT_ICON_LRU_CAPACITY: usize = 32;

pub(in crate::state) struct SpotlightIconLru {
    pub(in crate::state) entries: HashMap<String, (Pixels, bool, u64)>,
    clock: u64,
    capacity: usize,
}

impl SpotlightIconLru {
    pub(in crate::state) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    pub(in crate::state) fn get(&mut self, key: &str) -> Option<(Pixels, bool)> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        self.entries.get_mut(key).map(|(px, has, last_used)| {
            *last_used = tick;
            (px.clone(), *has)
        })
    }

    pub(in crate::state) fn insert(&mut self, key: String, pixels: Pixels, has_icon: bool) {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if self.entries.len() >= self.capacity
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, last_used))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(key, (pixels, has_icon, tick));
    }

    pub(in crate::state) fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
    }
}

/// Maximum number of cached straight-alpha `128x128` Apps Launcher tile icons held in memory.
/// Sized comfortably above typical Start Menu catalogs (150–350 shortcuts) so reopening Apps
/// Launcher hits cache with zero re-decoding while staying bounded via LRU eviction.
pub(in crate::state) const APPS_LAUNCHER_ICON_CACHE_CAPACITY: usize = 512;

pub(in crate::state) struct LauncherIconLru {
    entries: HashMap<String, LauncherIconEntry>,
    clock: u64,
    capacity: usize,
}

/// One cached Apps Launcher tile: straight-alpha `RGBA8` plus its prebuilt linear-premultiplied
/// mip chain (built once on the decoding worker so reopening never re-runs Lanczos on the UI thread).
struct LauncherIconEntry {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    mips: Option<Arc<MipmapIconPayload>>,
    last_used: u64,
}

impl LauncherIconLru {
    pub(in crate::state) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    fn touch(&mut self, key: &str) -> Option<&LauncherIconEntry> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = tick;
        Some(entry)
    }

    pub(in crate::state) fn capacity(&self) -> usize {
        self.capacity
    }

    pub(in crate::state) fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Refreshes `last_used` timestamps in reverse priority order so earlier entries in `ids`
    /// (recents, page 1, ...) become the newest LRU entries and resist eviction longest.
    pub(in crate::state) fn promote_priority_order(&mut self, ids: &[String]) {
        for id in ids.iter().rev() {
            let _ = self.touch(id);
        }
    }

    pub(in crate::state) fn get(&mut self, key: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.touch(key)
            .map(|entry| (entry.width, entry.height, entry.rgba.clone()))
    }

    pub(in crate::state) fn get_mips(&mut self, key: &str) -> Option<Arc<MipmapIconPayload>> {
        self.touch(key).and_then(|entry| entry.mips.clone())
    }

    pub(in crate::state) fn insert(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        mips: Option<Arc<MipmapIconPayload>>,
    ) {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if self.entries.len() >= self.capacity
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(
            key,
            LauncherIconEntry {
                width,
                height,
                rgba,
                mips,
                last_used: tick,
            },
        );
    }
}
