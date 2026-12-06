//! Persistent Dock Pin Storage (`PinStore` at `%APPDATA%\rune-mac-shell\dock_pins.json`)
//! and Live Windows Recycle Bin status, 256px icon extraction, open, and empty APIs.

use std::collections::HashMap;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SEE_MASK_DEFAULT, SHGSI_ICONLOCATION, SHGSI_SYSICONINDEX, SHIL_JUMBO, SHQUERYRBINFO,
    SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL, SHERB_NOCONFIRMATION, SHELLEXECUTEINFOW,
    SHEmptyRecycleBinW, SHGetImageList, SHGetStockIconInfo, SHQueryRecycleBinW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, PrivateExtractIconsW, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, w};

use crate::icons::{IconRgba, hicon_to_rgba, normalize_icon_to_square};
use crate::monitor_topology::DockEdge;
use crate::raii::OwnedHIcon;
use crate::window_tracker::{
    PinnedShortcut, detect_system_locale_is_zh, load_pinned_taskbar_shortcuts, normalize_app_id,
    normalize_path_key,
};
use crate::{ComGuard, Result, ShellWin32Error, is_process_shutting_down};

// ---------------------------------------------------------------------------
// Persistent Shell Settings (`ShellSettings` & `ShellSettingsStore`)
// ---------------------------------------------------------------------------

/// Current persisted schema version (`4`: adds Dock Batch 2 preferences — `show_recents`,
/// `downloads_stack`, `downloads_folder`, `icon_tiles`, `dock_icon_size_dip`, and
/// `dock_magnify_percent` — with seamless backward-compatible migration from v1/v2/v3).
pub const SHELL_SETTINGS_SCHEMA_VERSION: u32 = 4;

/// Default resting Dock icon size in DIP (`44 DIP`).
pub const DEFAULT_DOCK_ICON_SIZE_DIP: u32 = 44;
/// Minimum configurable resting Dock icon size in DIP (`32 DIP`).
pub const MIN_DOCK_ICON_SIZE_DIP: u32 = 32;
/// Maximum configurable resting Dock icon size in DIP (`72 DIP`).
pub const MAX_DOCK_ICON_SIZE_DIP: u32 = 72;

/// Default hover magnification percentage (`148` = `1.48x`).
pub const DEFAULT_DOCK_MAGNIFY_PERCENT: u32 = 148;
/// Minimum hover magnification percentage (`100` = `1.00x`, fisheye disabled).
pub const MIN_DOCK_MAGNIFY_PERCENT: u32 = 100;
/// Maximum hover magnification percentage (`200` = `2.00x`).
pub const MAX_DOCK_MAGNIFY_PERCENT: u32 = 200;

/// Maximum number of recently quit unpinned applications retained in [`RecentAppStore`].
pub const MAX_RECENT_APPS: usize = 3;

/// Maximum number of recently launched applications retained in [`AppsRecentStore`].
pub const MAX_APPS_LAUNCHER_RECENTS: usize = 6;

/// Canonical virtual `app_id` for the pinnable Dock Apps Launcher slot.
pub const APPS_LAUNCHER_APP_ID: &str = "rune:apps";

/// Persistent user preferences backed by `%APPDATA%\rune-mac-shell\settings.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSettings {
    /// Settings schema version (`1` legacy -> `2` visible desktop Dock -> `3` Smart Dodge on -> `4` Batch 2/3 Dock prefs).
    pub schema_version: u32,
    /// Active UI language code (`"zh"` or `"en"`).
    pub language: String,
    /// Whether Always Auto-Hide is enabled for the bottom Dock (`false` by default: Dock remains
    /// visible on an unobstructed desktop and automatically dodges maximized/overlapping windows).
    pub dock_auto_hide: bool,
    /// Whether Smart Dodge automatically hides the Dock when windows are maximized, fullscreen,
    /// or overlap the bottom Dock zone (`true` by default).
    pub dodge_maximized: bool,
    /// Whether `TrayTracker` defers `Shell_TrayWnd` proxy creation until on-demand activation so
    /// Win11 native WinUI 3 flyouts (`Quick Settings` / Calendar) remain conflict-free (`false` default).
    pub tray_proxy_on_demand: bool,
    /// Whether unread red notification badges are rendered on Dock icons (`true` default).
    pub dock_badges_enabled: bool,
    /// Whether GPU VSync Genie minimize/restore funnel animations are enabled (`true` default).
    pub genie_enabled: bool,
    /// Whether the Recent Apps section (up to 3 recently quit unpinned apps) is shown (`true` default).
    pub show_recents: bool,
    /// Whether the Downloads Stack item is shown left of the Recycle Bin (`true` default).
    pub downloads_stack: bool,
    /// Optional custom folder path for the Downloads Stack (`None` defaults to `FOLDERID_Downloads`).
    pub downloads_folder: Option<String>,
    /// Whether extracted Dock app icons are normalized onto `n = 4.0` squircle tiles (`true` default).
    pub icon_tiles: bool,
    /// Configured resting Dock icon size in DIP (clamped `32..=72`, default `44`).
    pub dock_icon_size_dip: u32,
    /// Configured maximum Dock hover magnification in percent (clamped `100..=200`, default `148` = `1.48x`).
    pub dock_magnify_percent: u32,
    /// Legacy setting retained for schema compatibility (singleton Dock now migrates across displays).
    pub secondary_docks: bool,
    /// Preferred screen edge where the global singleton Dock is anchored (`Bottom` / `Left` / `Right`).
    pub dock_position: DockEdge,
    /// When `true` (default), allows bottom-edge cross-monitor Dock migration across separate spaces.
    /// When `false`, permanently pins the Dock to the primary display.
    pub separate_spaces: bool,
    /// Whether the virtual `rune:apps` Apps Launcher icon is shown in the Dock (`true` default).
    pub show_apps_launcher: bool,
}

impl Default for ShellSettings {
    fn default() -> Self {
        Self {
            schema_version: SHELL_SETTINGS_SCHEMA_VERSION,
            language: if detect_system_locale_is_zh() {
                "zh".to_string()
            } else {
                "en".to_string()
            },
            dock_auto_hide: false,
            dodge_maximized: true,
            tray_proxy_on_demand: false,
            dock_badges_enabled: true,
            genie_enabled: true,
            show_recents: true,
            downloads_stack: true,
            downloads_folder: None,
            icon_tiles: true,
            dock_icon_size_dip: DEFAULT_DOCK_ICON_SIZE_DIP,
            dock_magnify_percent: DEFAULT_DOCK_MAGNIFY_PERCENT,
            secondary_docks: true,
            dock_position: DockEdge::Bottom,
            separate_spaces: true,
            show_apps_launcher: true,
        }
    }
}

impl ShellSettings {
    /// Returns `true` if `language` selects Simplified/Traditional Chinese (`"zh*"`).
    pub fn is_zh(&self) -> bool {
        let lower = self.language.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            true
        } else if lower.starts_with("en") {
            false
        } else {
            detect_system_locale_is_zh()
        }
    }

    /// Returns a copy with `dock_icon_size_dip` (`32..=72`), `dock_magnify_percent` (`100..=200`),
    /// and optional `downloads_folder` normalized cleanly.
    pub fn normalized(mut self) -> Self {
        self.dock_icon_size_dip = self
            .dock_icon_size_dip
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.dock_magnify_percent = self
            .dock_magnify_percent
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.downloads_folder = self
            .downloads_folder
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self
    }

    /// Returns the clamped resting Dock icon size in DIP as `f32` (`32.0..=72.0`).
    pub fn dock_icon_size_dip_f32(&self) -> f32 {
        self.dock_icon_size_dip
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP) as f32
    }

    /// Returns the clamped Dock hover magnification factor (`1.0..=2.0`).
    pub fn dock_magnify_scale(&self) -> f32 {
        (self
            .dock_magnify_percent
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT) as f32)
            / 100.0
    }
}

/// Serializes [`ShellSettings`] into formatted UTF-8 JSON.
pub fn encode_settings_json(settings: &ShellSettings) -> String {
    let norm = settings.clone().normalized();
    let mut out = format!(
        "{{\n  \"schema_version\": {},\n  \"language\": ",
        norm.schema_version.max(SHELL_SETTINGS_SCHEMA_VERSION)
    );
    json_escape_str(&norm.language, &mut out);
    out.push_str(",\n  \"dock_auto_hide\": ");
    out.push_str(if norm.dock_auto_hide { "true" } else { "false" });
    out.push_str(",\n  \"dodge_maximized\": ");
    out.push_str(if norm.dodge_maximized { "true" } else { "false" });
    out.push_str(",\n  \"tray_proxy_on_demand\": ");
    out.push_str(if norm.tray_proxy_on_demand {
        "true"
    } else {
        "false"
    });
    out.push_str(",\n  \"dock_badges_enabled\": ");
    out.push_str(if norm.dock_badges_enabled {
        "true"
    } else {
        "false"
    });
    out.push_str(",\n  \"genie_enabled\": ");
    out.push_str(if norm.genie_enabled { "true" } else { "false" });
    out.push_str(",\n  \"show_recents\": ");
    out.push_str(if norm.show_recents { "true" } else { "false" });
    out.push_str(",\n  \"downloads_stack\": ");
    out.push_str(if norm.downloads_stack { "true" } else { "false" });
    out.push_str(",\n  \"downloads_folder\": ");
    match &norm.downloads_folder {
        Some(folder) => json_escape_str(folder, &mut out),
        None => out.push_str("null"),
    }
    out.push_str(",\n  \"icon_tiles\": ");
    out.push_str(if norm.icon_tiles { "true" } else { "false" });
    out.push_str(",\n  \"dock_icon_size_dip\": ");
    out.push_str(&norm.dock_icon_size_dip.to_string());
    out.push_str(",\n  \"dock_magnify_percent\": ");
    out.push_str(&norm.dock_magnify_percent.to_string());
    out.push_str(",\n  \"secondary_docks\": ");
    out.push_str(if norm.secondary_docks { "true" } else { "false" });
    out.push_str(",\n  \"dock_position\": ");
    json_escape_str(norm.dock_position.as_str(), &mut out);
    out.push_str(",\n  \"separate_spaces\": ");
    out.push_str(if norm.separate_spaces { "true" } else { "false" });
    out.push_str(",\n  \"show_apps_launcher\": ");
    out.push_str(if norm.show_apps_launcher {
        "true"
    } else {
        "false"
    });
    out.push_str("\n}\n");
    out
}

/// Parses [`ShellSettings`] from UTF-8 JSON produced by [`encode_settings_json`].
pub fn decode_settings_json(input: &str) -> Result<ShellSettings> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'{')?;
    // Files without `schema_version` are treated as schema v1 so migration can upgrade defaults.
    let mut out = ShellSettings {
        schema_version: 1,
        ..ShellSettings::default()
    };
    if cur.peek() == Some(b'}') {
        return Ok(out.normalized());
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        match key.as_str() {
            "schema_version" => {
                out.schema_version = cur.parse_u32()?;
            }
            "language" => {
                let lang = cur.parse_string()?;
                let trimmed = lang.trim();
                if !trimmed.is_empty() {
                    out.language = trimmed.to_ascii_lowercase();
                }
            }
            "dock_auto_hide" => {
                out.dock_auto_hide = cur.parse_bool()?;
            }
            "dodge_maximized" => {
                out.dodge_maximized = cur.parse_bool()?;
            }
            "tray_proxy_on_demand" => {
                out.tray_proxy_on_demand = cur.parse_bool()?;
            }
            "dock_badges_enabled" => {
                out.dock_badges_enabled = cur.parse_bool()?;
            }
            "genie_enabled" => {
                out.genie_enabled = cur.parse_bool()?;
            }
            "show_recents" => {
                out.show_recents = cur.parse_bool()?;
            }
            "downloads_stack" => {
                out.downloads_stack = cur.parse_bool()?;
            }
            "downloads_folder" => {
                out.downloads_folder = cur
                    .parse_optional_string()?
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            "icon_tiles" => {
                out.icon_tiles = cur.parse_bool()?;
            }
            "dock_icon_size_dip" => {
                out.dock_icon_size_dip = cur
                    .parse_u32()?
                    .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
            }
            "dock_magnify_percent" => {
                out.dock_magnify_percent = cur
                    .parse_u32()?
                    .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
            }
            "secondary_docks" => {
                out.secondary_docks = cur.parse_bool()?;
            }
            "dock_position" => {
                out.dock_position = DockEdge::from_str_lossy(&cur.parse_string()?);
            }
            "separate_spaces" => {
                out.separate_spaces = cur.parse_bool()?;
            }
            "show_apps_launcher" => {
                out.show_apps_launcher = cur.parse_bool()?;
            }
            _ => cur.skip_unknown_value()?,
        }
        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b'}') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or '}' in settings JSON".into(),
                ));
            }
        }
    }
    cur.expect_byte(b'}')?;
    Ok(out.normalized())
}

/// Persistent settings store reading/writing `%APPDATA%\rune-mac-shell\settings.json` atomically.
#[derive(Debug, Clone)]
pub struct ShellSettingsStore {
    path: PathBuf,
    settings: ShellSettings,
}

impl ShellSettingsStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\settings.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("settings.json"),
        )
    }

    /// Loads settings from `%APPDATA%\rune-mac-shell\settings.json`, or creates and saves defaults.
    pub fn load_or_default() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-settings.json"));
        Self::load_or_default_at(path)
    }

    /// Loads settings from a specific `path`, or initializes [`ShellSettings::default()`] and saves.
    pub fn load_or_default_at(path: PathBuf) -> Self {
        Self::load_or_seed_at(path, ShellSettings::default)
    }

    /// Loads settings from `path`, or runs `seed_fn` to initialize and persist if missing/corrupt.
    pub fn load_or_seed_at<F>(path: PathBuf, seed_fn: F) -> Self
    where
        F: FnOnce() -> ShellSettings,
    {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(mut settings) = decode_settings_json(&text)
        {
            if settings.schema_version < SHELL_SETTINGS_SCHEMA_VERSION {
                // Migrate legacy configs:
                // - v1 -> v4: reset legacy always-hide to false and enable Smart Dodge (`true`).
                // - v2 -> v4: preserve user's `dock_auto_hide` choice while enabling Smart Dodge (`true`).
                // - v3 -> v4: preserve all v3 preferences and populate clamped Batch 2 defaults.
                if settings.schema_version < 2 {
                    settings.dock_auto_hide = false;
                }
                if settings.schema_version < 3 {
                    settings.dodge_maximized = true;
                }
                settings.schema_version = SHELL_SETTINGS_SCHEMA_VERSION;
                settings = settings.normalized();
                let store = Self { path, settings };
                let _ = store.save();
                return store;
            }
            return Self {
                path,
                settings: settings.normalized(),
            };
        }

        let settings = seed_fn().normalized();
        let store = Self { path, settings };
        let _ = store.save();
        store
    }

    /// Returns a reference to the current [`ShellSettings`].
    pub fn settings(&self) -> &ShellSettings {
        &self.settings
    }

    /// Returns a mutable reference to [`ShellSettings`] (call [`Self::save`] after mutating).
    pub fn settings_mut(&mut self) -> &mut ShellSettings {
        &mut self.settings
    }

    /// Updates `language` (`"zh"` or `"en"`) and atomically saves to disk.
    pub fn set_language(&mut self, language: impl Into<String>) -> Result<()> {
        self.settings.language = language.into();
        self.save()
    }

    /// Updates `dock_auto_hide` and atomically saves to disk.
    pub fn set_dock_auto_hide(&mut self, enabled: bool) -> Result<()> {
        self.settings.dock_auto_hide = enabled;
        self.save()
    }

    /// Updates `tray_proxy_on_demand` and atomically saves to disk.
    pub fn set_tray_proxy_on_demand(&mut self, on_demand: bool) -> Result<()> {
        self.settings.tray_proxy_on_demand = on_demand;
        self.save()
    }

    /// Updates `dock_badges_enabled` and atomically saves to disk.
    pub fn set_dock_badges_enabled(&mut self, enabled: bool) -> Result<()> {
        self.settings.dock_badges_enabled = enabled;
        self.save()
    }

    /// Updates `genie_enabled` and atomically saves to disk.
    pub fn set_genie_enabled(&mut self, enabled: bool) -> Result<()> {
        self.settings.genie_enabled = enabled;
        self.save()
    }

    /// Updates `show_recents` and atomically saves to disk.
    pub fn set_show_recents(&mut self, enabled: bool) -> Result<()> {
        self.settings.show_recents = enabled;
        self.save()
    }

    /// Updates `downloads_stack` and atomically saves to disk.
    pub fn set_downloads_stack(&mut self, enabled: bool) -> Result<()> {
        self.settings.downloads_stack = enabled;
        self.save()
    }

    /// Updates `downloads_folder` (`None` or empty string restores `FOLDERID_Downloads`) and saves atomically.
    pub fn set_downloads_folder(&mut self, folder: Option<String>) -> Result<()> {
        self.settings.downloads_folder = folder
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.save()
    }

    /// Updates `icon_tiles` and atomically saves to disk.
    pub fn set_icon_tiles(&mut self, enabled: bool) -> Result<()> {
        self.settings.icon_tiles = enabled;
        self.save()
    }

    /// Updates `dock_icon_size_dip` (clamped `32..=72`) and atomically saves to disk.
    pub fn set_dock_icon_size_dip(&mut self, size_dip: u32) -> Result<()> {
        self.settings.dock_icon_size_dip =
            size_dip.clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.save()
    }

    /// Updates `dock_magnify_percent` (clamped `100..=200`) and atomically saves to disk.
    pub fn set_dock_magnify_percent(&mut self, percent: u32) -> Result<()> {
        self.settings.dock_magnify_percent =
            percent.clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.save()
    }

    /// Updates `secondary_docks` (legacy schema field) and atomically saves to disk.
    pub fn set_secondary_docks(&mut self, enabled: bool) -> Result<()> {
        self.settings.secondary_docks = enabled;
        self.save()
    }

    /// Updates `dock_position` (`Bottom` / `Left` / `Right`) and atomically saves to disk.
    pub fn set_dock_position(&mut self, edge: DockEdge) -> Result<()> {
        self.settings.dock_position = edge;
        self.save()
    }

    /// Updates `separate_spaces` (cross-monitor singleton Dock follow) and atomically saves to disk.
    pub fn set_separate_spaces(&mut self, enabled: bool) -> Result<()> {
        self.settings.separate_spaces = enabled;
        self.save()
    }

    /// Updates `show_apps_launcher` (`rune:apps` Dock slot visibility) and atomically saves to disk.
    pub fn set_show_apps_launcher(&mut self, enabled: bool) -> Result<()> {
        self.settings.show_apps_launcher = enabled;
        self.save()
    }

    /// Replaces the entire [`ShellSettings`] struct (normalizing bounds) and atomically saves to disk.
    pub fn update(&mut self, settings: ShellSettings) -> Result<()> {
        self.settings = settings.normalized();
        self.save()
    }

    /// Atomically persists settings to disk via sibling temp write + `MoveFileExW`.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(&self.path, &encode_settings_json(&self.settings), "settings.json")
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) fn atomic_write_json_file(path: &Path, json: &str, fallback_name: &str) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create store dir {}: {e}",
                parent.display()
            ))
        })?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(fallback_name);
    let tmp_name = format!("{file_name}.tmp.{}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    if let Err(e) = std::fs::write(&tmp_path, json) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::InvalidState(format!(
            "write temp {}: {e}",
            tmp_path.display()
        )));
    }

    let wide_src = HSTRING::from(tmp_path.as_os_str());
    let wide_dst = HSTRING::from(path.as_os_str());
    if let Err(e) = unsafe {
        MoveFileExW(
            &wide_src,
            &wide_dst,
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::win32("MoveFileExW(atomic_write_json_file)", e));
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Persistent Dock Pins (`PinStore`)
// ---------------------------------------------------------------------------

/// Persistent Dock pin list backed by `%APPDATA%\rune-mac-shell\dock_pins.json`.
///
/// On first run (when the JSON file does not yet exist), seeds automatically from Windows'
/// pinned taskbar shortcuts (`load_pinned_taskbar_shortcuts()`).
#[derive(Debug, Clone)]
pub struct PinStore {
    path: PathBuf,
    pins: Vec<PinnedShortcut>,
}

impl PinStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\dock_pins.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("dock_pins.json"),
        )
    }

    /// Loads pinned Dock apps from `%APPDATA%\rune-mac-shell\dock_pins.json`, seeding from
    /// `load_pinned_taskbar_shortcuts()` and persisting if the file does not yet exist.
    pub fn load_or_seed() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-dock-pins.json"));
        Self::load_or_seed_at(path, load_pinned_taskbar_shortcuts)
    }

    /// Loads from a custom `path`, or runs `seed_fn` to initialize and persist if missing.
    pub fn load_or_seed_at<F>(path: PathBuf, seed_fn: F) -> Self
    where
        F: FnOnce() -> Vec<PinnedShortcut>,
    {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(pins) = decode_pins_json(&text)
        {
            return Self { path, pins };
        }

        let pins = seed_fn();
        let store = Self { path, pins };
        let _ = store.save();
        store
    }

    /// Atomically persists the current pin list to disk as UTF-8 JSON by writing to a sibling
    /// temp file and replacing the target via `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(&self.path, &encode_pins_json(&self.pins), "dock_pins.json")
    }

    /// Returns `true` if `app_id` (case-insensitive) is currently pinned.
    pub fn is_pinned(&self, app_id: &str) -> bool {
        let target = normalize_app_id(app_id);
        if target.is_empty() {
            return false;
        }
        self.pins.iter().any(|p| {
            normalize_app_id(&p.app_id) == target
                || p.exe_path
                    .as_deref()
                    .is_some_and(|e| normalize_path_key(e) == target)
        })
    }

    /// Pins `shortcut` if not already present and persists to disk.
    /// Returns `Ok(true)` if newly added, `Ok(false)` if already pinned.
    pub fn pin_app(&mut self, shortcut: PinnedShortcut) -> Result<bool> {
        if self.contains_shortcut(&shortcut) {
            return Ok(false);
        }

        self.pins.push(shortcut);
        self.save()?;
        Ok(true)
    }

    /// Pins `shortcut` at pinned slot `index` (clamped to the end) if not already present, e.g.
    /// when a running/recent Dock icon is dropped between two pinned icons, and atomically
    /// persists the list (rolling the in-memory insert back if the write fails).
    /// Returns `Ok(true)` if newly inserted, `Ok(false)` if already pinned (no disk I/O).
    pub fn pin_app_at(&mut self, shortcut: PinnedShortcut, index: usize) -> Result<bool> {
        if self.contains_shortcut(&shortcut) {
            return Ok(false);
        }
        let at = index.min(self.pins.len());
        self.pins.insert(at, shortcut);
        if let Err(err) = self.save() {
            self.pins.remove(at);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns `true` when `shortcut` matches an existing pin by normalized `app_id` or `exe_path`
    /// (with identical Chromium-style `profile_directory`).
    fn contains_shortcut(&self, shortcut: &PinnedShortcut) -> bool {
        let norm_id = normalize_app_id(&shortcut.app_id);
        let norm_exe = shortcut.exe_path.as_deref().map(normalize_path_key);
        let norm_prof = shortcut
            .profile_directory
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase());

        self.pins.iter().any(|p| {
            let p_prof = p
                .profile_directory
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase());
            let profiles_match = p_prof == norm_prof;
            (!norm_id.is_empty() && normalize_app_id(&p.app_id) == norm_id && profiles_match)
                || (profiles_match
                    && norm_exe.as_ref().is_some_and(|ex| {
                        !ex.is_empty()
                            && p.exe_path
                                .as_deref()
                                .is_some_and(|pe| normalize_path_key(pe) == *ex)
                    }))
        })
    }

    /// Unpins `app_id` (case-insensitive) and persists to disk.
    /// Returns `Ok(true)` if an entry was removed, `Ok(false)` if not found.
    pub fn unpin_app(&mut self, app_id: &str) -> Result<bool> {
        let target = normalize_app_id(app_id);
        let before = self.pins.len();
        self.pins.retain(|p| {
            let id_match = normalize_app_id(&p.app_id) == target;
            let exe_match = p
                .exe_path
                .as_deref()
                .is_some_and(|e| normalize_path_key(e) == target);
            !(id_match || exe_match)
        });
        if self.pins.len() != before {
            self.save()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Moves the pinned shortcut at `from_idx` to `to_idx` (shifting intermediate slots so
    /// relative order of sibling pins is preserved) and atomically persists the updated list.
    ///
    /// - Returns `Ok(true)` when the slot order changed and was atomically saved to disk.
    /// - Returns `Ok(false)` without performing any disk I/O when `from_idx == to_idx` (in bounds).
    /// - Returns `Err(ShellWin32Error::InvalidState(_))` without mutating state or writing to disk
    ///   when either index is out of bounds (`>= self.pins.len()`).
    pub fn move_pin(&mut self, from_idx: usize, to_idx: usize) -> Result<bool> {
        let len = self.pins.len();
        if from_idx >= len || to_idx >= len {
            return Err(ShellWin32Error::InvalidState(format!(
                "move_pin index out of bounds: from_idx={from_idx}, to_idx={to_idx}, len={len}"
            )));
        }
        if from_idx == to_idx {
            return Ok(false);
        }
        let item = self.pins.remove(from_idx);
        self.pins.insert(to_idx, item);
        if let Err(err) = self.save() {
            let rollback = self.pins.remove(to_idx);
            self.pins.insert(from_idx, rollback);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the ordered slice of pinned shortcuts.
    pub fn pins(&self) -> &[PinnedShortcut] {
        &self.pins
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

// ---------------------------------------------------------------------------
// Zero-Dependency JSON Encoder & Decoder for `Vec<PinnedShortcut>`
// ---------------------------------------------------------------------------

pub(crate) fn json_escape_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serializes pinned shortcuts into formatted UTF-8 JSON.
pub fn encode_pins_json(pins: &[PinnedShortcut]) -> String {
    let mut out = String::from("[\n");
    for (idx, pin) in pins.iter().enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"app_id\": ");
        json_escape_str(&pin.app_id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&pin.title, &mut out);
        out.push_str(",\n    \"exe_path\": ");
        match &pin.exe_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"launch_path\": ");
        json_escape_str(&pin.launch_path.to_string_lossy(), &mut out);
        if let Some(ref prof) = pin.profile_directory {
            out.push_str(",\n    \"profile_directory\": ");
            json_escape_str(prof, &mut out);
        }
        out.push_str("\n  }");
        if idx + 1 < pins.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "JSON syntax error at byte {}: expected '{}', got {:?}",
                self.pos, expected as char, other
            ))),
        }
    }

    fn parse_string(&mut self) -> Result<String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                if self.pos >= self.bytes.len() {
                    return Err(ShellWin32Error::InvalidState(
                        "unexpected EOF in JSON string escape".into(),
                    ));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            // UTF-16 surrogate pair
                            if self.pos + 2 <= self.bytes.len()
                                && self.bytes[self.pos] == b'\\'
                                && self.bytes[self.pos + 1] == b'u'
                            {
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                        continue;
                                    }
                                }
                            }
                            return Err(ShellWin32Error::InvalidState(
                                "invalid UTF-16 surrogate in JSON".into(),
                            ));
                        }
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(ShellWin32Error::InvalidState(format!(
                            "unsupported JSON escape '\\{}'",
                            other as char
                        )));
                    }
                }
            } else {
                // Copy UTF-8 character cleanly from original str slice.
                let start = self.pos - 1;
                let rest = std::str::from_utf8(&self.bytes[start..]).map_err(|_| {
                    ShellWin32Error::InvalidState("invalid UTF-8 in JSON string".into())
                })?;
                let ch = rest.chars().next().ok_or_else(|| {
                    ShellWin32Error::InvalidState("unexpected EOF in JSON string".into())
                })?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        Err(ShellWin32Error::InvalidState(
            "unterminated JSON string".into(),
        ))
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        if self.pos + 4 > self.bytes.len() {
            return Err(ShellWin32Error::InvalidState(
                "truncated \\uXXXX escape in JSON".into(),
            ));
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| ShellWin32Error::InvalidState("invalid hex in \\uXXXX".into()))?;
        self.pos += 4;
        u16::from_str_radix(hex, 16)
            .map_err(|_| ShellWin32Error::InvalidState(format!("invalid hex '{hex}'")))
    }

    fn parse_optional_string(&mut self) -> Result<Option<String>> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(None)
        } else {
            self.parse_string().map(Some)
        }
    }

    fn parse_u32(&mut self) -> Result<u32> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ShellWin32Error::InvalidState(format!(
                "expected unsigned integer at byte {}",
                self.pos
            )));
        }
        let digits = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| ShellWin32Error::InvalidState("invalid integer bytes".into()))?;
        digits
            .parse::<u32>()
            .map_err(|e| ShellWin32Error::InvalidState(format!("invalid u32 '{digits}': {e}")))
    }

    fn parse_bool(&mut self) -> Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "expected boolean at byte {}",
                self.pos
            )))
        }
    }

    fn skip_unknown_value(&mut self) -> Result<()> {
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    let _ = self.parse_string()?;
                    self.expect_byte(b':')?;
                    self.skip_unknown_value()?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(ShellWin32Error::InvalidState(
                                "malformed JSON object".into(),
                            ));
                        }
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_unknown_value()?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => {
                            return Err(ShellWin32Error::InvalidState(
                                "malformed JSON array".into(),
                            ));
                        }
                    }
                }
            }
            Some(_) => {
                while self.pos < self.bytes.len()
                    && !matches!(self.bytes[self.pos], b',' | b'}' | b']')
                    && !self.bytes[self.pos].is_ascii_whitespace()
                {
                    self.pos += 1;
                }
                Ok(())
            }
            None => Err(ShellWin32Error::InvalidState("unexpected EOF in JSON".into())),
        }
    }
}

/// Parses pinned shortcuts from UTF-8 JSON produced by [`encode_pins_json`].
pub fn decode_pins_json(input: &str) -> Result<Vec<PinnedShortcut>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut app_id = String::new();
        let mut title = String::new();
        let mut exe_path: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;
        let mut profile_directory: Option<String> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "app_id" => app_id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "exe_path" => exe_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "launch_path" => {
                        launch_path = cur.parse_optional_string()?.map(PathBuf::from);
                    }
                    "profile_directory" => profile_directory = cur.parse_optional_string()?,
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in pin object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        if let Some(lp) = launch_path {
            out.push(PinnedShortcut {
                app_id,
                title,
                exe_path,
                launch_path: lp,
                profile_directory,
            });
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in pin array".into(),
                ));
            }
        }
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// Persistent Recent Apps (`RecentAppRecord` & `RecentAppStore`)
// ---------------------------------------------------------------------------

/// Persisted metadata for a recently quit unpinned application displayed in the Dock Recent Apps zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentAppRecord {
    pub app_id: String,
    pub title: String,
    pub exe_path: Option<PathBuf>,
    pub launch_path: Option<PathBuf>,
}

fn recent_matches_pin(rec: &RecentAppRecord, pin: &PinnedShortcut) -> bool {
    let rec_id = normalize_app_id(&rec.app_id);
    let pin_id = normalize_app_id(&pin.app_id);
    if !rec_id.is_empty() && !pin_id.is_empty() && rec_id == pin_id {
        return true;
    }
    let rec_has_profile = rec_id.contains("::profile=");
    let pin_has_profile = pin
        .profile_directory
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || pin_id.contains("::profile=");
    if rec_has_profile || pin_has_profile {
        return false;
    }
    if let (Some(re), Some(pe)) = (rec.exe_path.as_deref(), pin.exe_path.as_deref()) {
        let rk = normalize_path_key(re);
        let pk = normalize_path_key(pe);
        if !rk.is_empty() && rk == pk {
            return true;
        }
    }
    false
}

fn recents_same_identity(a: &RecentAppRecord, b: &RecentAppRecord) -> bool {
    let a_id = normalize_app_id(&a.app_id);
    let b_id = normalize_app_id(&b.app_id);
    if !a_id.is_empty() && !b_id.is_empty() && a_id == b_id {
        return true;
    }
    if a_id.contains("::profile=") || b_id.contains("::profile=") {
        return false;
    }
    if let (Some(ae), Some(be)) = (a.exe_path.as_deref(), b.exe_path.as_deref()) {
        let ak = normalize_path_key(ae);
        let bk = normalize_path_key(be);
        if !ak.is_empty() && ak == bk {
            return true;
        }
    }
    false
}

/// Serializes recent applications into formatted UTF-8 JSON.
pub fn encode_recents_json(recents: &[RecentAppRecord]) -> String {
    let mut out = String::from("[\n");
    for (idx, rec) in recents.iter().take(MAX_RECENT_APPS).enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"app_id\": ");
        json_escape_str(&rec.app_id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&rec.title, &mut out);
        out.push_str(",\n    \"exe_path\": ");
        match &rec.exe_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"launch_path\": ");
        match &rec.launch_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str("\n  }");
        if idx + 1 < recents.len().min(MAX_RECENT_APPS) {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

/// Parses recent applications from UTF-8 JSON produced by [`encode_recents_json`], deduplicating by
/// normalized `app_id` and capping to [`MAX_RECENT_APPS`].
pub fn decode_recents_json(input: &str) -> Result<Vec<RecentAppRecord>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out: Vec<RecentAppRecord> = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut app_id = String::new();
        let mut title = String::new();
        let mut exe_path: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "app_id" => app_id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "exe_path" => exe_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "launch_path" => launch_path = cur.parse_optional_string()?.map(PathBuf::from),
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in recent app object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        let trimmed_id = app_id.trim().to_string();
        if !trimmed_id.is_empty() && out.len() < MAX_RECENT_APPS {
            let candidate = RecentAppRecord {
                app_id: trimmed_id,
                title,
                exe_path,
                launch_path,
            };
            if !out.iter().any(|existing| recents_same_identity(existing, &candidate)) {
                out.push(candidate);
            }
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in recent apps array".into(),
                ));
            }
        }
    }

    Ok(out)
}

/// Persistent MRU store of up to [`MAX_RECENT_APPS`] (3) recently quit unpinned applications
/// backed by `%APPDATA%\rune-mac-shell\dock_recents.json`.
#[derive(Debug, Clone)]
pub struct RecentAppStore {
    path: PathBuf,
    recents: Vec<RecentAppRecord>,
}

impl RecentAppStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\dock_recents.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("dock_recents.json"),
        )
    }

    /// Loads recent apps from `%APPDATA%\rune-mac-shell\dock_recents.json`, or starts empty.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-dock-recents.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads recent apps from a custom `path`, or initializes an empty list without disk I/O.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(recents) = decode_recents_json(&text)
        {
            return Self { path, recents };
        }
        Self {
            path,
            recents: Vec::new(),
        }
    }

    /// Atomically persists the recent applications list to disk.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(
            &self.path,
            &encode_recents_json(&self.recents),
            "dock_recents.json",
        )
    }

    /// Records a recently quit unpinned app in MRU order (index 0 = most recent), deduplicated by
    /// `app_id` and capped at [`MAX_RECENT_APPS`].
    ///
    /// If `record` matches any shortcut in `pinned`, it is NOT added (and any stale matching
    /// recent entry is pruned), returning `Ok(false)`.
    pub fn record_quit(
        &mut self,
        mut record: RecentAppRecord,
        pinned: &[PinnedShortcut],
    ) -> Result<bool> {
        record.app_id = record.app_id.trim().to_string();
        if record.app_id.is_empty() {
            return Ok(false);
        }

        let prev = self.recents.clone();
        if pinned.iter().any(|p| recent_matches_pin(&record, p)) {
            self.recents.retain(|r| !recents_same_identity(r, &record));
            if self.recents != prev
                && let Err(err) = self.save()
            {
                self.recents = prev;
                return Err(err);
            }
            return Ok(false);
        }

        self.recents
            .retain(|r| !recents_same_identity(r, &record) && !pinned.iter().any(|p| recent_matches_pin(r, p)));
        self.recents.insert(0, record);
        self.recents.truncate(MAX_RECENT_APPS);

        if self.recents == prev {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.recents = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Prunes any recent entries that now belong to `pinned`, saving atomically only if changed.
    pub fn prune_pinned(&mut self, pinned: &[PinnedShortcut]) -> Result<bool> {
        let prev = self.recents.clone();
        self.recents
            .retain(|r| !pinned.iter().any(|p| recent_matches_pin(r, p)));
        if self.recents.len() == prev.len() {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.recents = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Removes a recent app by `app_id` (case-insensitive) and atomically persists if removed.
    pub fn remove(&mut self, app_id: &str) -> Result<bool> {
        let target = normalize_app_id(app_id);
        if target.is_empty() {
            return Ok(false);
        }
        let prev = self.recents.clone();
        self.recents.retain(|r| {
            let id_match = normalize_app_id(&r.app_id) == target;
            let exe_match = r
                .exe_path
                .as_deref()
                .is_some_and(|e| normalize_path_key(e) == target);
            !(id_match || exe_match)
        });
        if self.recents.len() == prev.len() {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.recents = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Clears all recent apps and atomically persists if non-empty.
    pub fn clear(&mut self) -> Result<bool> {
        if self.recents.is_empty() {
            return Ok(false);
        }
        let prev = std::mem::take(&mut self.recents);
        if let Err(err) = self.save() {
            self.recents = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the MRU-ordered slice of recent applications (`len() <= 3`).
    pub fn recents(&self) -> &[RecentAppRecord] {
        &self.recents
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

// ---------------------------------------------------------------------------
// Persistent Per-App Custom Icon Overrides (`IconOverrideStore`)
// ---------------------------------------------------------------------------

/// Serializes a case-insensitive `app_id -> icon_path` override map into deterministic UTF-8 JSON.
pub fn encode_icon_overrides_json(overrides: &HashMap<String, PathBuf>) -> String {
    let mut pairs: Vec<(&String, &PathBuf)> = overrides.iter().collect();
    pairs.sort_by_key(|(a, _)| *a);

    let mut out = String::from("{\n");
    for (idx, (k, v)) in pairs.iter().enumerate() {
        out.push_str("  ");
        json_escape_str(k, &mut out);
        out.push_str(": ");
        json_escape_str(&v.to_string_lossy(), &mut out);
        if idx + 1 < pairs.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// Parses an `app_id -> icon_path` override map from UTF-8 JSON, normalizing keys to lowercase.
pub fn decode_icon_overrides_json(input: &str) -> Result<HashMap<String, PathBuf>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'{')?;
    let mut out = HashMap::new();
    if cur.peek() == Some(b'}') {
        return Ok(out);
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        let val = cur.parse_optional_string()?;
        let norm_key = normalize_app_id(&key);
        if !norm_key.is_empty()
            && let Some(path_str) = val
        {
            let trimmed = path_str.trim();
            if !trimmed.is_empty() {
                out.insert(norm_key, PathBuf::from(trimmed));
            }
        }
        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b'}') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or '}' in icon overrides JSON".into(),
                ));
            }
        }
    }
    cur.expect_byte(b'}')?;
    Ok(out)
}

/// Persistent case-insensitive `app_id -> custom_icon_path` map backed by
/// `%APPDATA%\rune-mac-shell\icon_overrides.json`.
#[derive(Debug, Clone)]
pub struct IconOverrideStore {
    path: PathBuf,
    overrides: HashMap<String, PathBuf>,
}

impl IconOverrideStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\icon_overrides.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("icon_overrides.json"),
        )
    }

    /// Loads custom icon overrides from `%APPDATA%\rune-mac-shell\icon_overrides.json`, or starts empty.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-icon-overrides.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads custom icon overrides from `path`, or initializes an empty map without disk I/O.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(overrides) = decode_icon_overrides_json(&text)
        {
            return Self { path, overrides };
        }
        Self {
            path,
            overrides: HashMap::new(),
        }
    }

    /// Atomically persists the icon override map to disk.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(
            &self.path,
            &encode_icon_overrides_json(&self.overrides),
            "icon_overrides.json",
        )
    }

    /// Looks up a custom icon path for `app_id` (case-insensitive).
    pub fn get(&self, app_id: &str) -> Option<&Path> {
        let key = normalize_app_id(app_id);
        if key.is_empty() {
            return None;
        }
        self.overrides.get(&key).map(PathBuf::as_path)
    }

    /// Returns `true` if `app_id` (case-insensitive) has a custom icon override.
    pub fn contains(&self, app_id: &str) -> bool {
        self.get(app_id).is_some()
    }

    /// Sets or replaces the custom icon override for `app_id` (case-insensitive) and persists
    /// atomically. Returns `Ok(false)` without writing to disk if the identical override is already set.
    pub fn set_override(&mut self, app_id: &str, icon_path: impl Into<PathBuf>) -> Result<bool> {
        let key = normalize_app_id(app_id);
        let path = icon_path.into();
        if key.is_empty() || path.as_os_str().is_empty() {
            return Err(ShellWin32Error::InvalidState(
                "icon override requires non-empty app_id and path".into(),
            ));
        }
        if self.overrides.get(&key).is_some_and(|existing| existing == &path) {
            return Ok(false);
        }
        let prev = self.overrides.insert(key.clone(), path);
        if let Err(err) = self.save() {
            match prev {
                Some(old) => {
                    self.overrides.insert(key, old);
                }
                None => {
                    self.overrides.remove(&key);
                }
            }
            return Err(err);
        }
        Ok(true)
    }

    /// Removes the custom icon override for `app_id` (case-insensitive) and persists atomically.
    /// Returns `Ok(false)` without writing to disk if no override existed.
    pub fn remove_override(&mut self, app_id: &str) -> Result<bool> {
        let key = normalize_app_id(app_id);
        if key.is_empty() {
            return Ok(false);
        }
        let Some(prev) = self.overrides.remove(&key) else {
            return Ok(false);
        };
        if let Err(err) = self.save() {
            self.overrides.insert(key, prev);
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the underlying normalized override map.
    pub fn entries(&self) -> &HashMap<String, PathBuf> {
        &self.overrides
    }

    /// Returns the number of stored overrides.
    pub fn len(&self) -> usize {
        self.overrides.len()
    }

    /// Returns `true` if no overrides are stored.
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

// ---------------------------------------------------------------------------
// Persistent Apps Launcher Recent History (`AppsRecentRecord` & `AppsRecentStore`)
// ---------------------------------------------------------------------------

/// Persisted recently launched application entry shown in the Apps Launcher's Recent row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppsRecentRecord {
    pub id: String,
    pub title: String,
    pub launch_path: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub aumid: Option<String>,
}

fn apps_recent_same_identity(a: &AppsRecentRecord, b: &AppsRecentRecord) -> bool {
    let a_id = normalize_app_id(&a.id);
    let b_id = normalize_app_id(&b.id);
    if !a_id.is_empty() && !b_id.is_empty() && a_id == b_id {
        return true;
    }
    if let (Some(aa), Some(ba)) = (a.aumid.as_deref(), b.aumid.as_deref()) {
        let aa_t = aa.trim();
        let ba_t = ba.trim();
        if !aa_t.is_empty() && aa_t.eq_ignore_ascii_case(ba_t) {
            return true;
        }
    }
    if let (Some(al), Some(bl)) = (a.launch_path.as_deref(), b.launch_path.as_deref()) {
        let ak = normalize_path_key(al);
        let bk = normalize_path_key(bl);
        if !ak.is_empty() && ak == bk {
            return true;
        }
    }
    false
}

/// Serializes up to [`MAX_APPS_LAUNCHER_RECENTS`] (6) recent Apps Launcher items into UTF-8 JSON.
pub fn encode_apps_recent_json(items: &[AppsRecentRecord]) -> String {
    let cap = items.len().min(MAX_APPS_LAUNCHER_RECENTS);
    let mut out = String::from("[\n");
    for (idx, rec) in items.iter().take(cap).enumerate() {
        out.push_str("  {\n");
        out.push_str("    \"id\": ");
        json_escape_str(&rec.id, &mut out);
        out.push_str(",\n    \"title\": ");
        json_escape_str(&rec.title, &mut out);
        out.push_str(",\n    \"launch_path\": ");
        match &rec.launch_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"icon_path\": ");
        match &rec.icon_path {
            Some(p) => json_escape_str(&p.to_string_lossy(), &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\n    \"aumid\": ");
        match &rec.aumid {
            Some(a) => json_escape_str(a, &mut out),
            None => out.push_str("null"),
        }
        out.push_str("\n  }");
        if idx + 1 < cap {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

/// Parses recent Apps Launcher items from UTF-8 JSON, deduplicating by identity and capping at
/// [`MAX_APPS_LAUNCHER_RECENTS`] (6). Missing `"aumid"` fields default cleanly to `None` for
/// backward compatibility with older `apps_recent.json` files.
pub fn decode_apps_recent_json(input: &str) -> Result<Vec<AppsRecentRecord>> {
    let mut cur = JsonCursor::new(input);
    cur.expect_byte(b'[')?;
    let mut out: Vec<AppsRecentRecord> = Vec::new();
    if cur.peek() == Some(b']') {
        return Ok(out);
    }

    loop {
        cur.expect_byte(b'{')?;
        let mut id = String::new();
        let mut title = String::new();
        let mut launch_path: Option<PathBuf> = None;
        let mut icon_path: Option<PathBuf> = None;
        let mut aumid: Option<String> = None;

        if cur.peek() != Some(b'}') {
            loop {
                let key = cur.parse_string()?;
                cur.expect_byte(b':')?;
                match key.as_str() {
                    "id" => id = cur.parse_string()?,
                    "title" => title = cur.parse_string()?,
                    "launch_path" => launch_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "icon_path" => icon_path = cur.parse_optional_string()?.map(PathBuf::from),
                    "aumid" => {
                        aumid = cur
                            .parse_optional_string()?
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                    }
                    _ => cur.skip_unknown_value()?,
                }
                match cur.peek() {
                    Some(b',') => cur.pos += 1,
                    Some(b'}') => break,
                    _ => {
                        return Err(ShellWin32Error::InvalidState(
                            "expected ',' or '}' in apps_recent object".into(),
                        ));
                    }
                }
            }
        }
        cur.expect_byte(b'}')?;

        let trimmed_id = id.trim().to_string();
        if !trimmed_id.is_empty() && out.len() < MAX_APPS_LAUNCHER_RECENTS {
            let candidate = AppsRecentRecord {
                id: trimmed_id,
                title,
                launch_path,
                icon_path,
                aumid,
            };
            if !out
                .iter()
                .any(|existing| apps_recent_same_identity(existing, &candidate))
            {
                out.push(candidate);
            }
        }

        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b']') => break,
            _ => {
                return Err(ShellWin32Error::InvalidState(
                    "expected ',' or ']' in apps_recent array".into(),
                ));
            }
        }
    }

    Ok(out)
}

/// Persistent MRU store of up to [`MAX_APPS_LAUNCHER_RECENTS`] (6) recently launched applications
/// backed by `%APPDATA%\rune-mac-shell\apps_recent.json` (written strictly on launch, zero polling).
#[derive(Debug, Clone)]
pub struct AppsRecentStore {
    path: PathBuf,
    items: Vec<AppsRecentRecord>,
}

impl AppsRecentStore {
    /// Returns the default `%APPDATA%\rune-mac-shell\apps_recent.json` storage path.
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("rune-mac-shell")
                .join("apps_recent.json"),
        )
    }

    /// Loads recently launched Apps Launcher items from `%APPDATA%\rune-mac-shell\apps_recent.json`.
    pub fn load_or_empty() -> Self {
        let path = Self::default_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-apps-recent.json"));
        Self::load_or_empty_at(path)
    }

    /// Loads recently launched items from `path`, or starts empty with zero disk writes.
    pub fn load_or_empty_at(path: PathBuf) -> Self {
        if path.exists()
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(items) = decode_apps_recent_json(&text)
        {
            return Self { path, items };
        }
        Self {
            path,
            items: Vec::new(),
        }
    }

    /// Atomically persists the recent launcher list to disk.
    pub fn save(&self) -> Result<()> {
        atomic_write_json_file(
            &self.path,
            &encode_apps_recent_json(&self.items),
            "apps_recent.json",
        )
    }

    /// Prepends `record` to MRU index 0, deduplicating by identity, capping at 6 entries, and
    /// atomically persisting strictly on change (rolls back memory on disk error).
    pub fn record_launch(&mut self, mut record: AppsRecentRecord) -> Result<bool> {
        record.id = record.id.trim().to_string();
        if record.id.is_empty() {
            return Ok(false);
        }
        let prev = self.items.clone();
        self.items
            .retain(|existing| !apps_recent_same_identity(existing, &record));
        self.items.insert(0, record);
        self.items.truncate(MAX_APPS_LAUNCHER_RECENTS);

        if self.items == prev {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Removes an entry by case-insensitive `id` and atomically persists if removed.
    pub fn remove(&mut self, id: &str) -> Result<bool> {
        let target = normalize_app_id(id);
        if target.is_empty() {
            return Ok(false);
        }
        let prev = self.items.clone();
        self.items.retain(|r| normalize_app_id(&r.id) != target);
        if self.items.len() == prev.len() {
            return Ok(false);
        }
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Clears all entries and atomically persists if non-empty.
    pub fn clear(&mut self) -> Result<bool> {
        if self.items.is_empty() {
            return Ok(false);
        }
        let prev = std::mem::take(&mut self.items);
        if let Err(err) = self.save() {
            self.items = prev;
            return Err(err);
        }
        Ok(true)
    }

    /// Returns the MRU-ordered slice of recently launched apps (`len() <= 6`).
    pub fn items(&self) -> &[AppsRecentRecord] {
        &self.items
    }

    /// Returns the backing JSON file path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

// ---------------------------------------------------------------------------
// Live Windows Recycle Bin
// ---------------------------------------------------------------------------

/// Live state of the Windows Recycle Bin across all drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinStatus {
    pub item_count: u64,
    pub size_bytes: u64,
    pub is_empty: bool,
}

impl Default for RecycleBinStatus {
    fn default() -> Self {
        Self::initial_fast()
    }
}

impl RecycleBinStatus {
    /// Returns a zero-I/O initial empty Recycle Bin status (`0 ms`) so Dock Frame 0 renders
    /// immediately without calling `SHQueryRecycleBinW` synchronously on the main thread.
    #[inline]
    pub const fn initial_fast() -> Self {
        Self {
            item_count: 0,
            size_bytes: 0,
            is_empty: true,
        }
    }
}

/// Returns a zero-I/O initial Recycle Bin status (`0 ms`) for Frame-0 startup rendering.
#[inline]
pub const fn initial_recycle_bin_status() -> RecycleBinStatus {
    RecycleBinStatus::initial_fast()
}

/// Queries the Windows Recycle Bin total item count and size (`SHQueryRecycleBinW`).
///
/// **Startup note:** Never call this synchronously on the main thread during startup; use
/// [`initial_recycle_bin_status`] + [`query_recycle_bin_async`] / [`AsyncRecycleBinWatcher`].
pub fn query_recycle_bin() -> RecycleBinStatus {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() {
        let item_count = info.i64NumItems.max(0) as u64;
        let size_bytes = info.i64Size.max(0) as u64;
        RecycleBinStatus {
            item_count,
            size_bytes,
            is_empty: item_count == 0,
        }
    } else {
        RecycleBinStatus::initial_fast()
    }
}

/// Executes [`query_recycle_bin`] (`SHQueryRecycleBinW`) on the Windows threadpool
/// (`windows_threading::submit`) and delivers the resulting [`RecycleBinStatus`] to `on_ready`.
/// Returns immediately with zero synchronous disk/Shell I/O on the calling thread.
pub fn query_recycle_bin_async<F>(on_ready: F)
where
    F: FnOnce(RecycleBinStatus) + Send + 'static,
{
    windows_threading::submit(move || {
        let status = query_recycle_bin();
        on_ready(status);
    });
}

/// Launches a background [`query_recycle_bin`] call on the Windows threadpool and immediately
/// returns a one-shot [`mpsc::Receiver`] delivering the live [`RecycleBinStatus`].
pub fn query_recycle_bin_channel() -> mpsc::Receiver<RecycleBinStatus> {
    let (tx, rx) = mpsc::sync_channel(1);
    query_recycle_bin_async(move |status| {
        let _ = tx.try_send(status);
    });
    rx
}

type RecycleBinUpdateCallback = Arc<dyn Fn(RecycleBinStatus) + Send + Sync>;

struct RecycleBinWatcherShared {
    status: Mutex<RecycleBinStatus>,
    updated_dirty: AtomicBool,
    on_update: Mutex<Option<RecycleBinUpdateCallback>>,
    refresh_pending: AtomicBool,
    in_flight: AtomicBool,
    shutdown: AtomicBool,
}

/// Reusable non-blocking background Recycle Bin watcher backed by `windows_threading::submit`.
///
/// - [`Self::new`] performs **zero** disk/Shell I/O and spawns **zero** threads, returning
///   [`RecycleBinStatus::initial_fast()`] immediately for Dock Frame 0.
/// - [`Self::request_refresh`] atomically coalesces bursts and dispatches at most one in-flight
///   `SHQueryRecycleBinW` work item onto the Windows threadpool with zero permanent idle threads.
pub struct AsyncRecycleBinWatcher {
    shared: Arc<RecycleBinWatcherShared>,
}

impl Default for AsyncRecycleBinWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncRecycleBinWatcher {
    /// Creates a new watcher initialized to [`RecycleBinStatus::initial_fast()`] with `0 ms` I/O.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(RecycleBinWatcherShared {
                status: Mutex::new(RecycleBinStatus::initial_fast()),
                updated_dirty: AtomicBool::new(false),
                on_update: Mutex::new(None),
                refresh_pending: AtomicBool::new(false),
                in_flight: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
            }),
        }
    }

    /// Registers a callback invoked on the background threadpool whenever a refresh
    /// completes with an updated [`RecycleBinStatus`].
    pub fn set_on_update(&self, cb: RecycleBinUpdateCallback) {
        *self
            .shared
            .on_update
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Returns the most recently observed [`RecycleBinStatus`] without performing any I/O.
    pub fn cached_status(&self) -> RecycleBinStatus {
        *self.shared.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Non-blocking pull: returns `Some(status)` once when a background query has produced a fresh
    /// status since the previous call, or `None` if no new update is pending.
    pub fn try_take_updated(&self) -> Option<RecycleBinStatus> {
        if self.shared.updated_dirty.swap(false, Ordering::AcqRel) {
            Some(self.cached_status())
        } else {
            None
        }
    }

    /// Schedules a coalesced background `SHQueryRecycleBinW` refresh via `windows_threading::submit`.
    /// Returns immediately with zero blocking I/O on the calling thread.
    pub fn request_refresh(&self) {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        self.shared.refresh_pending.store(true, Ordering::Release);
        if !self.shared.in_flight.swap(true, Ordering::AcqRel) {
            let shared = Arc::clone(&self.shared);
            windows_threading::submit(move || {
                loop {
                    if shared.shutdown.load(Ordering::Acquire) || is_process_shutting_down() {
                        shared.in_flight.store(false, Ordering::Release);
                        break;
                    }
                    if !shared.refresh_pending.swap(false, Ordering::AcqRel) {
                        shared.in_flight.store(false, Ordering::Release);
                        // Re-check after clearing `in_flight` to eliminate the lost-wakeup race.
                        if !shared.refresh_pending.load(Ordering::Acquire)
                            || shared.in_flight.swap(true, Ordering::AcqRel)
                        {
                            break;
                        }
                        continue;
                    }

                    let next = query_recycle_bin();
                    let prev = {
                        let mut guard = shared.status.lock().unwrap_or_else(|e| e.into_inner());
                        let old = *guard;
                        *guard = next;
                        old
                    };
                    shared.updated_dirty.store(true, Ordering::Release);
                    let cb = shared
                        .on_update
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if let Some(cb) = cb
                        && next != prev
                    {
                        cb(next);
                    }
                }
            });
        }
    }
}

impl Drop for AsyncRecycleBinWatcher {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
    }
}

fn extract_icon_from_resource_dll(path_wide: &[u16], icon_index: i32, size: i32) -> Option<IconRgba> {
    let mut fixed = [0u16; 260];
    let copy_len = path_wide.len().min(259);
    fixed[..copy_len].copy_from_slice(&path_wide[..copy_len]);
    let mut icons = [HICON::default(); 1];
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        PrivateExtractIconsW(
            &fixed,
            icon_index,
            size,
            size,
            Some(&mut icons),
            Some(&mut icon_id),
            0,
        )
    };
    if extracted == 0 || icons[0].0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(icons[0]);
    hicon_to_rgba(icons[0]).ok()
}

/// Extracts the crisp Windows 11 Dock-tier (`256x256`) Recycle Bin stock icon
/// (`SIID_RECYCLER` when empty, `SIID_RECYCLERFULL` when non-empty) strictly via
/// `SHGetStockIconInfo(..., SHGSI_SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO)` (or native
/// `256x256` resource fallback) normalized with high-quality Lanczos3 resampling (never `SHGSI_LARGEICON`).
pub fn extract_recycle_bin_icon(is_empty: bool) -> Option<IconRgba> {
    let _com = ComGuard::init_sta();
    let target_px = crate::icons::DOCK_ICON_SIZE;
    let siid = if is_empty {
        SIID_RECYCLER
    } else {
        SIID_RECYCLERFULL
    };

    let opaque_span = |ic: &IconRgba| -> u32 {
        crate::icons::opaque_max_dim_for_icon(ic)
    };

    // 1. Primary: SHGetStockIconInfo(SHGSI_SYSICONINDEX) -> SHGetImageList(SHIL_JUMBO) 256x256.
    let mut best: Option<IconRgba> = None;
    let mut sii_idx = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    if unsafe { SHGetStockIconInfo(siid, SHGSI_SYSICONINDEX, &mut sii_idx) }.is_ok()
        && let Ok(image_list) = unsafe { SHGetImageList::<IImageList>(SHIL_JUMBO as i32) }
        && let Ok(hicon) = unsafe { image_list.GetIcon(sii_idx.iSysImageIndex, ILD_TRANSPARENT.0) }
        && !hicon.0.is_null()
    {
        let _guard = OwnedHIcon(hicon);
        if let Ok(rgba) = hicon_to_rgba(hicon)
            && opaque_span(&rgba) > 0
        {
            best = Some(rgba);
        }
    }

    // 2. If Jumbo returned a small/stamped asset (< 128px), also try SHGSI_ICONLOCATION -> PrivateExtractIconsW(256).
    if best.as_ref().is_none_or(|ic| opaque_span(ic) < 128) {
        let mut sii_loc = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        if unsafe { SHGetStockIconInfo(siid, SHGSI_ICONLOCATION, &mut sii_loc) }.is_ok() {
            let nul = sii_loc
                .szPath
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(sii_loc.szPath.len());
            if nul > 0
                && let Some(rgba) = extract_icon_from_resource_dll(
                    &sii_loc.szPath[..=nul.min(259)],
                    sii_loc.iIcon,
                    target_px as i32,
                )
                && opaque_span(&rgba) > best.as_ref().map_or(0, opaque_span)
            {
                best = Some(rgba);
            }
        }
    }

    // 3. Final fallback: direct Windows 10/11 imageres.dll stock Recycle Bin resource IDs (-55 empty / -54 full).
    if best.as_ref().is_none_or(|ic| opaque_span(ic) < 128) {
        let imageres_w = w!(r"C:\Windows\System32\imageres.dll");
        let imageres = unsafe { imageres_w.as_wide() };
        let res_id = if is_empty { -55 } else { -54 };
        if let Some(rgba) = extract_icon_from_resource_dll(imageres, res_id, target_px as i32)
            && opaque_span(&rgba) > best.as_ref().map_or(0, opaque_span)
        {
            best = Some(rgba);
        }
    }

    best.map(|ic| normalize_icon_to_square(ic.width, ic.height, ic.pixels))
}

/// Opens the Recycle Bin folder (`shell:RecycleBinFolder`) in File Explorer.
pub fn open_recycle_bin() -> Result<()> {
    let _com = ComGuard::init_sta();
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: w!("open"),
        lpFile: w!("shell:RecycleBinFolder"),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW(RecycleBin)", e))
}

/// Empties the Windows Recycle Bin (`SHEmptyRecycleBinW`).
/// Returns `Ok(())` cleanly if the Recycle Bin is already empty.
pub fn empty_recycle_bin() -> Result<()> {
    if query_recycle_bin().is_empty {
        return Ok(());
    }
    let _com = ComGuard::init_sta();
    match unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == E_UNEXPECTED => Ok(()),
        Err(e) => Err(ShellWin32Error::win32("SHEmptyRecycleBinW", e)),
    }
}

#[cfg(test)]
mod tests;
