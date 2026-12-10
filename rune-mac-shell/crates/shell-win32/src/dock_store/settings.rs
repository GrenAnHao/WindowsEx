use std::path::{Path, PathBuf};

use crate::monitor_topology::DockEdge;
use crate::window_tracker::{SystemLocale, detect_system_locale};
use crate::{Result, ShellWin32Error};

use super::json::{JsonCursor, atomic_write_json_file, json_escape_str};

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

/// Persistent user preferences backed by `%APPDATA%\rune-mac-shell\settings.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSettings {
    /// Settings schema version (`1` legacy -> `2` visible desktop Dock -> `3` Smart Dodge on -> `4` Batch 2/3 Dock prefs).
    pub schema_version: u32,
    /// Active UI language BCP 47 tag (`"zh-CN"`, `"zh-TW"`, `"zh-HK"`, or `"en-US"`;
    /// backward-compatible with legacy `"zh"`, `"zh-tw"`, `"zh-hk"`, `"en"`).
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
            language: detect_system_locale().code().to_string(),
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
    /// Resolves `language` (canonical BCP 47 or legacy short codes) into [`SystemLocale`], falling
    /// back to the active Windows user UI language when empty or unrecognized.
    pub fn locale(&self) -> SystemLocale {
        SystemLocale::from_code(&self.language).unwrap_or_else(detect_system_locale)
    }

    /// Returns `true` if `language` selects Simplified/Traditional Chinese (`"zh*"`).
    pub fn is_zh(&self) -> bool {
        self.locale().is_chinese()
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
                    out.language = trimmed.to_string();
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

    /// Updates `language` (`"zh-CN"`, `"zh-TW"`, `"zh-HK"`, or `"en-US"`) and atomically saves to disk.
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
