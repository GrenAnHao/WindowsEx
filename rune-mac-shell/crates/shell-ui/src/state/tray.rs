use std::collections::{HashMap, HashSet};

use rune::Pixels;

use super::common::load_straight_rgba;

/// Which MenuBar button currently owns an open popover (used to render the active highlight pill).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuBarTriggerKind {
    AppleMenu,
    WindowMenu,
    WorkspaceMenu,
    Widgets,
    Settings,
    Network,
    Battery,
    ControlCenter,
    Clock,
}

/// Popover trigger payload emitted by MenuBar buttons, carrying the exact horizontal anchor
/// (`anchor_x_dip`) measured from Rune layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuBarPopoverTrigger {
    AppleMenu { anchor_x_dip: f32 },
    WindowMenu { anchor_x_dip: f32 },
    WorkspaceMenu { anchor_x_dip: f32 },
    Widgets { anchor_x_dip: f32 },
    Settings { anchor_x_dip: f32 },
    Network { anchor_x_dip: f32 },
    Battery { anchor_x_dip: f32 },
    ControlCenter { anchor_x_dip: f32 },
    Clock { anchor_x_dip: f32 },
}

impl MenuBarPopoverTrigger {
    /// Returns the trigger kind corresponding to this payload.
    pub fn kind(self) -> MenuBarTriggerKind {
        match self {
            Self::AppleMenu { .. } => MenuBarTriggerKind::AppleMenu,
            Self::WindowMenu { .. } => MenuBarTriggerKind::WindowMenu,
            Self::WorkspaceMenu { .. } => MenuBarTriggerKind::WorkspaceMenu,
            Self::Widgets { .. } => MenuBarTriggerKind::Widgets,
            Self::Settings { .. } => MenuBarTriggerKind::Settings,
            Self::Network { .. } => MenuBarTriggerKind::Network,
            Self::Battery { .. } => MenuBarTriggerKind::Battery,
            Self::ControlCenter { .. } => MenuBarTriggerKind::ControlCenter,
            Self::Clock { .. } => MenuBarTriggerKind::Clock,
        }
    }

    /// Returns the horizontal anchor center in MenuBar-window DIPs.
    pub fn anchor_x_dip(self) -> f32 {
        match self {
            Self::AppleMenu { anchor_x_dip }
            | Self::WindowMenu { anchor_x_dip }
            | Self::WorkspaceMenu { anchor_x_dip }
            | Self::Widgets { anchor_x_dip }
            | Self::Settings { anchor_x_dip }
            | Self::Network { anchor_x_dip }
            | Self::Battery { anchor_x_dip }
            | Self::ControlCenter { anchor_x_dip }
            | Self::Clock { anchor_x_dip } => anchor_x_dip,
        }
    }
}

/// Pointer click event forwarded from a MenuBar System Tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClickEvent {
    LeftClick,
    DoubleClick,
    RightClick,
}

/// Canonical pixel hash representing an intentional transparent blank blink-off frame or a
/// `1200 ms` Ghost-Hold blank frame (no image primitive drawn, fixed slot width preserved).
pub const BLANK_FRAME_HASH: u64 = 0;

/// Runtime Windows System Tray slot identity `(owner_hwnd, u_id)`.
pub type TrayRuntimeKey = (isize, u32);

/// Cache key for bounded per-slot `rune::Pixels` tray icon texture reuse.
///
/// Uses `(owner_hwnd, u_id)` whenever a live HWND is present (`hwnd != 0`), falling back to the
/// entry's string ID only for registry-only / synthetic entries without an HWND.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TraySlotCacheKey {
    Runtime(isize, u32),
    FallbackId(String),
}

impl TraySlotCacheKey {
    /// Builds a runtime cache key from `(owner_hwnd, u_id)` when `hwnd != 0`, or falls back to `id`.
    #[inline]
    pub fn from_runtime_or_id(runtime_id: TrayRuntimeKey, id: &str) -> Self {
        if runtime_id.0 != 0 {
            Self::Runtime(runtime_id.0, runtime_id.1)
        } else {
            Self::FallbackId(id.to_string())
        }
    }
}

#[derive(Clone, Debug)]
struct TrayPixelCacheEntry {
    pixels: Pixels,
    has_icon: bool,
    frame_revision: u64,
    frame_hash: u64,
    is_blank_frame: bool,
}

/// Bounded per-slot `rune::Pixels` texture cache for real-time System Tray icons.
///
/// Enforces the zero-VRAM-leak invariant across continuous blinking (`7,200+` toggles/hour):
/// - Never freezes the first frame permanently by static `stable_key`; updates immediately whenever
///   `(frame_revision, frame_hash, is_blank_frame)` changes.
/// - Reuses **one** `rune::Pixels` handle per active [`TraySlotCacheKey`], overwriting pixels
///   in-place (`load_straight_rgba` -> `rune::ImageCache::rgba_into` -> `generation += 1` + in-place
///   `ImageAtlas` rect overwrite via `staging.write_texture_rect`).
/// - Skips pixel uploads on blank frames while keeping the slot's `Pixels` handle warm so
///   `Visible -> Blank -> Visible` cycles never allocate new atlas slots.
/// - Evicts removed slots immediately via [`Self::retain_active`], allowing Rune's
///   `ImageAtlas::end_frame` to free their shelf rectangles once the handle drops.
#[derive(Clone, Debug, Default)]
pub struct TrayPixelCache {
    entries: HashMap<TraySlotCacheKey, TrayPixelCacheEntry>,
    upload_count: u64,
}

impl TrayPixelCache {
    /// Creates an empty bounded tray pixel cache.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently cached active tray slots (strictly `<= active_slots`).
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no tray slots are cached.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total number of non-blank in-place pixel uploads performed across this cache's lifetime.
    #[inline]
    pub fn upload_count(&self) -> u64 {
        self.upload_count
    }

    /// Returns the latest `frame_revision` recorded for `key`, if cached.
    #[inline]
    pub fn slot_revision(&self, key: &TraySlotCacheKey) -> Option<u64> {
        self.entries.get(key).map(|e| e.frame_revision)
    }

    /// Returns the latest `frame_hash` recorded for `key`, if cached.
    #[inline]
    pub fn slot_frame_hash(&self, key: &TraySlotCacheKey) -> Option<u64> {
        self.entries.get(key).map(|e| e.frame_hash)
    }

    /// Returns `(pixels_id, generation)` of the cached [`Pixels`] handle for `key`, if present.
    #[inline]
    pub fn slot_pixels_signature(&self, key: &TraySlotCacheKey) -> Option<(u64, u64)> {
        self.entries.get(key).map(|e| e.pixels.signature())
    }

    /// Synchronizes `key` against `(frame_revision, frame_hash, is_blank_frame)`, calling
    /// `provide_straight_rgba` **only** when a non-blank frame actually changed and needs an
    /// in-place [`Pixels`] overwrite.
    ///
    /// Returns `(pixels_handle, has_icon)`.
    pub fn sync_slot_lazy(
        &mut self,
        key: TraySlotCacheKey,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        provide_straight_rgba: impl FnOnce() -> Option<(u32, u32, Vec<u8>)>,
    ) -> (Pixels, bool) {
        let effective_hash = if is_blank_frame {
            BLANK_FRAME_HASH
        } else {
            frame_hash
        };
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.frame_revision == frame_revision
                && entry.frame_hash == effective_hash
                && entry.is_blank_frame == is_blank_frame
            {
                return (entry.pixels.clone(), entry.has_icon);
            }
            entry.frame_revision = frame_revision;
            entry.frame_hash = effective_hash;
            entry.is_blank_frame = is_blank_frame;
            if !is_blank_frame {
                if let Some((w, h, rgba)) = provide_straight_rgba() {
                    let ok = load_straight_rgba(&entry.pixels, w, h, rgba);
                    entry.has_icon = ok;
                    if ok {
                        self.upload_count = self.upload_count.saturating_add(1);
                    }
                } else {
                    entry.has_icon = false;
                }
            }
            return (entry.pixels.clone(), entry.has_icon);
        }

        let pixels = Pixels::new();
        let has_icon = if is_blank_frame {
            false
        } else if let Some((w, h, rgba)) = provide_straight_rgba() {
            let ok = load_straight_rgba(&pixels, w, h, rgba);
            if ok {
                self.upload_count = self.upload_count.saturating_add(1);
            }
            ok
        } else {
            false
        };
        self.entries.insert(
            key,
            TrayPixelCacheEntry {
                pixels: pixels.clone(),
                has_icon,
                frame_revision,
                frame_hash: effective_hash,
                is_blank_frame,
            },
        );
        (pixels, has_icon)
    }

    /// Eager convenience wrapper around [`Self::sync_slot_lazy`].
    #[inline]
    pub fn sync_slot(
        &mut self,
        key: TraySlotCacheKey,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        straight_rgba: Option<(u32, u32, Vec<u8>)>,
    ) -> (Pixels, bool) {
        self.sync_slot_lazy(key, frame_revision, frame_hash, is_blank_frame, || {
            straight_rgba
        })
    }

    /// Immediately evicts any cached slot not present in `active_keys`, dropping its [`Pixels`]
    /// handle so Rune reclaims its atlas slot on the next `ImageAtlas::end_frame`.
    pub fn retain_active(&mut self, active_keys: &HashSet<TraySlotCacheKey>) {
        if !self.entries.is_empty() {
            self.entries.retain(|k, _| active_keys.contains(k));
        }
    }

    /// Immediately removes and drops the cached slot for `key`, returning `true` if present.
    #[inline]
    pub fn remove(&mut self, key: &TraySlotCacheKey) -> bool {
        self.entries.remove(key).is_some()
    }
}

/// One live Windows System Tray icon item rendered in the right-side MenuBar strip.
#[derive(Clone)]
pub struct TrayIconViewItem {
    pub id: String,
    pub tooltip: String,
    pub icon: Pixels,
    pub has_icon: bool,
    pub is_promoted: bool,
    /// Runtime slot identity `(owner_hwnd, u_id)` (`(0, 0)` for synthetic/registry-only items).
    pub runtime_id: TrayRuntimeKey,
    /// Monotonic visual frame revision incremented strictly when `frame_hash` changes.
    pub frame_revision: u64,
    /// Fast 64-bit pixel hash of the active frame (`BLANK_FRAME_HASH == 0` when blank).
    pub frame_hash: u64,
    /// `true` for intentional transparent blink-off frames and `1200 ms` Ghost-Hold frames:
    /// skips both the `pixels_fit` image primitive and monogram fallback while preserving the
    /// fixed slot box (`0.0 px` horizontal jitter).
    pub is_blank_frame: bool,
    /// `true` while unread blink detection is active (`>= 2` switches in `1.6 s`; cleared after
    /// `2.2 s` idle or user click).
    pub is_blinking: bool,
}

impl TrayIconViewItem {
    /// Creates a tray icon item with no bitmap populated yet (renders a clean monogram badge).
    pub fn new(id: impl Into<String>, tooltip: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            tooltip: tooltip.into(),
            icon: Pixels::new(),
            has_icon: false,
            is_promoted: false,
            runtime_id: (0, 0),
            frame_revision: 0,
            frame_hash: BLANK_FRAME_HASH,
            is_blank_frame: false,
            is_blinking: false,
        }
    }

    /// Marks this tray icon as promoted (`NotifyIconSettings::IsPromoted == 1`).
    pub fn with_promoted(mut self, promoted: bool) -> Self {
        self.is_promoted = promoted;
        self
    }

    /// Attaches the Win32 runtime slot identity `(owner_hwnd, u_id)`.
    pub fn with_runtime_id(mut self, runtime_id: TrayRuntimeKey) -> Self {
        self.runtime_id = runtime_id;
        self
    }

    /// Sets the real-time frame metadata (`frame_revision`, `frame_hash`, `is_blank_frame`, `is_blinking`).
    pub fn with_frame_state(
        mut self,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        is_blinking: bool,
    ) -> Self {
        self.frame_revision = frame_revision;
        self.frame_hash = if is_blank_frame {
            BLANK_FRAME_HASH
        } else {
            frame_hash
        };
        self.is_blank_frame = is_blank_frame;
        self.is_blinking = is_blinking;
        self
    }

    /// Marks this slot as currently rendering an intentional transparent blank / Ghost-Hold frame.
    pub fn with_blank_frame(mut self, is_blank_frame: bool) -> Self {
        self.is_blank_frame = is_blank_frame;
        if is_blank_frame {
            self.frame_hash = BLANK_FRAME_HASH;
        }
        self
    }

    /// Sets whether unread blink detection is currently active for this tray icon.
    pub fn with_blinking(mut self, is_blinking: bool) -> Self {
        self.is_blinking = is_blinking;
        self
    }

    /// Returns `true` when this slot must render an empty transparent fixed-width box (skipping
    /// both `pixels_fit` and monogram fallback).
    #[inline]
    pub fn is_effectively_blank(&self) -> bool {
        self.is_blank_frame
    }

    /// Transitions this item in-place to an intentional blank / Ghost-Hold frame while preserving
    /// its underlying [`Pixels`] handle for zero-allocation recovery on the next visible frame.
    pub fn set_blank_frame(&mut self, frame_revision: u64) {
        self.frame_revision = frame_revision;
        self.frame_hash = BLANK_FRAME_HASH;
        self.is_blank_frame = true;
    }

    /// Updates this item's [`Pixels`] handle in-place with a visible straight-alpha RGBA8 frame.
    pub fn set_visible_rgba_frame(
        &mut self,
        frame_revision: u64,
        frame_hash: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) {
        self.frame_revision = frame_revision;
        self.frame_hash = frame_hash;
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
            self.is_blank_frame = false;
        }
    }

    /// Creates a tray icon item with straight-alpha sRGB RGBA8 icon pixels loaded into [`Pixels`].
    pub fn with_straight_rgba(
        id: impl Into<String>,
        tooltip: impl Into<String>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let mut item = Self::new(id, tooltip);
        item.set_straight_rgba(width, height, rgba);
        item
    }

    /// Loads straight-alpha sRGB RGBA8 pixels into this tray item's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
            self.is_blank_frame = false;
        }
    }
}

/// Semantic shell action commands emitted by MenuBar, Control Center, Volume HUD, Dock,
/// and Option-alternate menus for consumption by `shell-app` and `shell-win32`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    ToggleDoNotDisturb,
    ToggleReduceMotion,
    ShowVolumeHud { level: u8, muted: bool },
    HideVolumeHud,
    CloseAllWindows { app_id: Option<String> },
    MinimizeAllWindows { app_id: Option<String> },
    ForceQuitApp { app_id: Option<String> },
    HideOtherApps { target_app_id: Option<String> },
    OpenSystemInfo,
    LockScreen { skip_confirm: bool },
    Sleep { skip_confirm: bool },
    Restart { skip_confirm: bool },
    ShutDown { skip_confirm: bool },
    SignOut { skip_confirm: bool },
}

impl ShellAction {
    /// Parses a canonical menu action ID (taking `option_alt_held` into account) into a typed
    /// [`ShellAction`] when applicable.
    pub fn from_menu_action_id(action_id: &str, option_alt_held: bool) -> Option<Self> {
        if let Some(app_id) = action_id.strip_prefix("dock:close_all:") {
            return Some(Self::CloseAllWindows {
                app_id: Some(app_id.to_string()),
            });
        }
        if let Some(app_id) = action_id.strip_prefix("dock:force_quit:") {
            return Some(Self::ForceQuitApp {
                app_id: Some(app_id.to_string()),
            });
        }
        if let Some(app_id) = action_id.strip_prefix("dock:hide_others:") {
            return Some(Self::HideOtherApps {
                target_app_id: Some(app_id.to_string()),
            });
        }
        match action_id {
            "apple:system_info" => Some(Self::OpenSystemInfo),
            "apple:about" if option_alt_held => Some(Self::OpenSystemInfo),
            "apple:lock_direct" => Some(Self::LockScreen { skip_confirm: true }),
            "apple:lock" => Some(Self::LockScreen {
                skip_confirm: option_alt_held,
            }),
            "apple:sleep_direct" => Some(Self::Sleep { skip_confirm: true }),
            "apple:sleep" => Some(Self::Sleep {
                skip_confirm: option_alt_held,
            }),
            "apple:restart_direct" => Some(Self::Restart { skip_confirm: true }),
            "apple:restart" => Some(Self::Restart {
                skip_confirm: option_alt_held,
            }),
            "apple:shutdown_direct" => Some(Self::ShutDown { skip_confirm: true }),
            "apple:shutdown" => Some(Self::ShutDown {
                skip_confirm: option_alt_held,
            }),
            "apple:sign_out_direct" => Some(Self::SignOut { skip_confirm: true }),
            "apple:sign_out" => Some(Self::SignOut {
                skip_confirm: option_alt_held,
            }),
            "win:close_all" => Some(Self::CloseAllWindows { app_id: None }),
            "win:close" if option_alt_held => Some(Self::CloseAllWindows { app_id: None }),
            "win:minimize_all" => Some(Self::MinimizeAllWindows { app_id: None }),
            "win:minimize" if option_alt_held => Some(Self::MinimizeAllWindows { app_id: None }),
            "win:force_quit" => Some(Self::ForceQuitApp { app_id: None }),
            "dock:hide_others" => Some(Self::HideOtherApps {
                target_app_id: None,
            }),
            "dock:force_quit" => Some(Self::ForceQuitApp { app_id: None }),
            "cc:toggle_dnd" => Some(Self::ToggleDoNotDisturb),
            "cc:toggle_reduce_motion" => Some(Self::ToggleReduceMotion),
            _ => None,
        }
    }
}

/// Snapshot of the Tahoe top-right mini Volume HUD overlay state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeHudState {
    pub visible: bool,
    pub level: u8,
    pub muted: bool,
    pub deadline_ms: u64,
    pub opacity: f32,
}

impl Default for VolumeHudState {
    fn default() -> Self {
        Self {
            visible: false,
            level: 0,
            muted: false,
            deadline_ms: 0,
            opacity: 0.0,
        }
    }
}
