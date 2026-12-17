use std::path::{Path, PathBuf};

use crate::monitor_topology::DockEdge;
use crate::window_tracker::{SystemLocale, detect_system_locale};
use crate::{Result, ShellWin32Error};

use super::json::{JsonCursor, atomic_write_json_file, json_escape_str};

/// Current persisted schema version (`8`: enables MenuBar tray hover focus highlight by default
/// and migrates v1–v7 configs seamlessly).
pub const SHELL_SETTINGS_SCHEMA_VERSION: u32 = 8;

/// Default backdrop blur strength percentage (`100` = `1.00x`).
pub const DEFAULT_GLASS_BLUR_STRENGTH: u32 = 100;
/// Minimum configurable backdrop blur strength percentage (`25` = `0.25x`).
pub const MIN_GLASS_BLUR_STRENGTH: u32 = 25;
/// Maximum configurable backdrop blur strength percentage (`150` = `1.50x`).
pub const MAX_GLASS_BLUR_STRENGTH: u32 = 150;

/// Default Liquid Glass refraction & specular rim intensity percentage (`100` = `1.00x`).
pub const DEFAULT_GLASS_REFRACTION_STRENGTH: u32 = 100;
/// Minimum Liquid Glass refraction intensity percentage (`0` = subtle rim only).
pub const MIN_GLASS_REFRACTION_STRENGTH: u32 = 0;
/// Maximum Liquid Glass refraction intensity percentage (`150` = `1.50x`).
pub const MAX_GLASS_REFRACTION_STRENGTH: u32 = 150;

/// Default Launchpad presentation mode (`true` = classic fullscreen Launchpad).
pub const DEFAULT_LAUNCHPAD_FULLSCREEN: bool = true;
/// Default fullscreen Launchpad grid columns (`7`).
pub const DEFAULT_LAUNCHPAD_COLUMNS: u32 = 7;
/// Minimum fullscreen Launchpad grid columns (`5`).
pub const MIN_LAUNCHPAD_COLUMNS: u32 = 5;
/// Maximum fullscreen Launchpad grid columns (`9`).
pub const MAX_LAUNCHPAD_COLUMNS: u32 = 9;
/// Default fullscreen Launchpad grid rows (`5`).
pub const DEFAULT_LAUNCHPAD_ROWS: u32 = 5;
/// Minimum fullscreen Launchpad grid rows (`3`).
pub const MIN_LAUNCHPAD_ROWS: u32 = 3;
/// Maximum fullscreen Launchpad grid rows (`6`).
pub const MAX_LAUNCHPAD_ROWS: u32 = 6;

/// Default MenuBar system tray icon spacing in DIPs (`6 DIP`).
pub const DEFAULT_MENUBAR_TRAY_SPACING_DIP: u32 = 6;
/// Minimum MenuBar system tray icon spacing in DIPs (`1 DIP`).
pub const MIN_MENUBAR_TRAY_SPACING_DIP: u32 = 1;
/// Maximum MenuBar system tray icon spacing in DIPs (`14 DIP`).
pub const MAX_MENUBAR_TRAY_SPACING_DIP: u32 = 14;
/// Default MenuBar system tray icon hover focus highlight visibility (`true`: enabled by default).
pub const DEFAULT_MENUBAR_TRAY_HOVER_BG: bool = true;
/// Default MenuBar backdrop mode (`false`: Tahoe transparent integrating into wallpaper).
pub const DEFAULT_MENUBAR_FROSTED_BAR: bool = false;

/// Default top MenuBar WorkArea reservation (`true`: maximized windows start below MenuBar).
pub const DEFAULT_RESERVE_MENUBAR_WORKAREA: bool = true;
/// Default bottom Dock WorkArea reservation (`false`: only active when Dock is non-auto-hide).
pub const DEFAULT_RESERVE_DOCK_WORKAREA: bool = false;
/// Default Game Mode state (`false`: fullscreen edge-peek stays enabled unless opted in).
pub const DEFAULT_GAME_MODE: bool = false;

/// Window minimize/restore animation style persisted in `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowAnimationStyle {
    /// Classic macOS Genie funnel warp animation.
    #[default]
    Genie,
    /// Uniform rectangular scale toward/from the Dock icon.
    Scale,
    /// Gentle shrink and opacity fade without heavy mesh warping.
    Fade,
    /// Disable minimize/restore window animations cleanly.
    Off,
}

impl WindowAnimationStyle {
    /// Canonical lowercase JSON token representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Genie => "genie",
            Self::Scale => "scale",
            Self::Fade => "fade",
            Self::Off => "off",
        }
    }

    /// Parses a serialized JSON token lossily, falling back to [`Self::Genie`].
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "scale" => Self::Scale,
            "fade" => Self::Fade,
            "off" | "none" => Self::Off,
            _ => Self::Genie,
        }
    }

    /// Encodes the style as a compact `u8` for lock-free atomic storage.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Genie => 0,
            Self::Scale => 1,
            Self::Fade => 2,
            Self::Off => 3,
        }
    }

    /// Decodes a compact `u8` representation, falling back to [`Self::Genie`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Scale,
            2 => Self::Fade,
            3 => Self::Off,
            _ => Self::Genie,
        }
    }
}

/// Shell backdrop glass and blur mode persisted in `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlassEffectStyle {
    /// Full Liquid Glass refraction, chromatic rim, and balanced Gaussian blur.
    #[default]
    LiquidGlass,
    /// Lightweight speed-optimized frosted blur without heavy optical refraction.
    LightBlur,
    /// Semi-transparent tinted surfaces without live DWM Gaussian blur passes.
    Translucent,
    /// Near-opaque high-legibility matte surfaces (matches Reduce Transparency).
    Solid,
}

impl GlassEffectStyle {
    /// Canonical lowercase JSON token representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LiquidGlass => "liquid_glass",
            Self::LightBlur => "light_blur",
            Self::Translucent => "translucent",
            Self::Solid => "solid",
        }
    }

    /// Parses a serialized JSON token lossily, falling back to [`Self::LiquidGlass`].
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "light_blur" | "light" => Self::LightBlur,
            "translucent" => Self::Translucent,
            "solid" | "off" => Self::Solid,
            _ => Self::LiquidGlass,
        }
    }

    /// Encodes the style as a compact `u8` for lock-free atomic storage.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::LiquidGlass => 0,
            Self::LightBlur => 1,
            Self::Translucent => 2,
            Self::Solid => 3,
        }
    }

    /// Decodes a compact `u8` representation, falling back to [`Self::LiquidGlass`].
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::LightBlur,
            2 => Self::Translucent,
            3 => Self::Solid,
            _ => Self::LiquidGlass,
        }
    }
}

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
    /// Legacy boolean retained for v1-v4 schema compatibility (derived from `window_animation_style != Off`).
    pub genie_enabled: bool,
    /// Selected minimize/restore window animation style (`Genie` default).
    pub window_animation_style: WindowAnimationStyle,
    /// Selected backdrop frosted glass style (`LiquidGlass` default).
    pub glass_effect_style: GlassEffectStyle,
    /// Configured backdrop blur strength percentage (clamped `25..=150`, default `100`).
    pub glass_blur_strength: u32,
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
    /// Whether `rune:apps` opens the classic fullscreen Launchpad (`true` default) or compact card (`false`).
    pub launchpad_fullscreen: bool,
    /// Configured grid columns when fullscreen Launchpad is active (clamped `5..=9`, default `7`).
    pub launchpad_columns: u32,
    /// Configured grid rows when fullscreen Launchpad is active (clamped `3..=6`, default `5`).
    pub launchpad_rows: u32,
    /// Spacing between top MenuBar tray app icons in DIPs (clamped `1..=14`, default `6`).
    pub menubar_tray_spacing_dip: u32,
    /// Whether hovering a MenuBar tray app icon renders a hover focus highlight (`true` default).
    pub menubar_tray_hover_bg: bool,
    /// Whether MenuBar renders a full-width frosted/liquid glass bar (`true`) vs transparent wallpaper blend (`false` default).
    pub menubar_frosted_bar: bool,
    /// Whether the top MenuBar reserves system WorkArea (`true` default).
    pub reserve_menubar_workarea: bool,
    /// Whether a permanently visible Dock reserves bottom system WorkArea (`false` default; always `false` when hidden).
    pub reserve_dock_workarea: bool,
    /// Configured Liquid Glass refraction and specular intensity percentage (clamped `0..=150`, default `100`).
    pub glass_refraction_strength: u32,
    /// Whether Game Mode suppresses edge-peek & Home Indicator while a fullscreen window is focused (`false` default).
    pub game_mode: bool,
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
            window_animation_style: WindowAnimationStyle::Genie,
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_blur_strength: DEFAULT_GLASS_BLUR_STRENGTH,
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
            launchpad_fullscreen: DEFAULT_LAUNCHPAD_FULLSCREEN,
            launchpad_columns: DEFAULT_LAUNCHPAD_COLUMNS,
            launchpad_rows: DEFAULT_LAUNCHPAD_ROWS,
            menubar_tray_spacing_dip: DEFAULT_MENUBAR_TRAY_SPACING_DIP,
            menubar_tray_hover_bg: DEFAULT_MENUBAR_TRAY_HOVER_BG,
            menubar_frosted_bar: DEFAULT_MENUBAR_FROSTED_BAR,
            reserve_menubar_workarea: DEFAULT_RESERVE_MENUBAR_WORKAREA,
            reserve_dock_workarea: DEFAULT_RESERVE_DOCK_WORKAREA,
            glass_refraction_strength: DEFAULT_GLASS_REFRACTION_STRENGTH,
            game_mode: DEFAULT_GAME_MODE,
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
    /// `glass_blur_strength` (`25..=150`), `genie_enabled`, and optional `downloads_folder` normalized.
    pub fn normalized(mut self) -> Self {
        self.dock_icon_size_dip = self
            .dock_icon_size_dip
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.dock_magnify_percent = self
            .dock_magnify_percent
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.glass_blur_strength = self
            .glass_blur_strength
            .clamp(MIN_GLASS_BLUR_STRENGTH, MAX_GLASS_BLUR_STRENGTH);
        self.glass_refraction_strength = self
            .glass_refraction_strength
            .clamp(MIN_GLASS_REFRACTION_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH);
        self.launchpad_columns = self
            .launchpad_columns
            .clamp(MIN_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_COLUMNS);
        self.launchpad_rows = self
            .launchpad_rows
            .clamp(MIN_LAUNCHPAD_ROWS, MAX_LAUNCHPAD_ROWS);
        self.menubar_tray_spacing_dip = self
            .menubar_tray_spacing_dip
            .clamp(MIN_MENUBAR_TRAY_SPACING_DIP, MAX_MENUBAR_TRAY_SPACING_DIP);
        self.genie_enabled = self.window_animation_style != WindowAnimationStyle::Off;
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
    out.push_str(",\n  \"window_animation_style\": ");
    json_escape_str(norm.window_animation_style.as_str(), &mut out);
    out.push_str(",\n  \"glass_effect_style\": ");
    json_escape_str(norm.glass_effect_style.as_str(), &mut out);
    out.push_str(",\n  \"glass_blur_strength\": ");
    out.push_str(&norm.glass_blur_strength.to_string());
    out.push_str(",\n  \"launchpad_fullscreen\": ");
    out.push_str(if norm.launchpad_fullscreen { "true" } else { "false" });
    out.push_str(",\n  \"launchpad_columns\": ");
    out.push_str(&norm.launchpad_columns.to_string());
    out.push_str(",\n  \"launchpad_rows\": ");
    out.push_str(&norm.launchpad_rows.to_string());
    out.push_str(",\n  \"menubar_tray_spacing_dip\": ");
    out.push_str(&norm.menubar_tray_spacing_dip.to_string());
    out.push_str(",\n  \"menubar_tray_hover_bg\": ");
    out.push_str(if norm.menubar_tray_hover_bg { "true" } else { "false" });
    out.push_str(",\n  \"menubar_frosted_bar\": ");
    out.push_str(if norm.menubar_frosted_bar { "true" } else { "false" });
    out.push_str(",\n  \"reserve_menubar_workarea\": ");
    out.push_str(if norm.reserve_menubar_workarea { "true" } else { "false" });
    out.push_str(",\n  \"reserve_dock_workarea\": ");
    out.push_str(if norm.reserve_dock_workarea { "true" } else { "false" });
    out.push_str(",\n  \"glass_refraction_strength\": ");
    out.push_str(&norm.glass_refraction_strength.to_string());
    out.push_str(",\n  \"game_mode\": ");
    out.push_str(if norm.game_mode { "true" } else { "false" });
    out.push_str("\n}\n");
    out
}

fn apply_decoded_setting_field(
    cur: &mut JsonCursor<'_>,
    key: &str,
    out: &mut ShellSettings,
    saw_window_animation_style: &mut bool,
    saw_genie_enabled: &mut bool,
) -> Result<()> {
    match key {
        "schema_version" => out.schema_version = cur.parse_u32()?,
        "language" => {
            let lang = cur.parse_string()?;
            let trimmed = lang.trim();
            if !trimmed.is_empty() {
                out.language = trimmed.to_string();
            }
        }
        "dock_auto_hide" => out.dock_auto_hide = cur.parse_bool()?,
        "dodge_maximized" => out.dodge_maximized = cur.parse_bool()?,
        "tray_proxy_on_demand" => out.tray_proxy_on_demand = cur.parse_bool()?,
        "dock_badges_enabled" => out.dock_badges_enabled = cur.parse_bool()?,
        "genie_enabled" => {
            *saw_genie_enabled = true;
            out.genie_enabled = cur.parse_bool()?;
        }
        "show_recents" => out.show_recents = cur.parse_bool()?,
        "downloads_stack" => out.downloads_stack = cur.parse_bool()?,
        "downloads_folder" => {
            out.downloads_folder = cur
                .parse_optional_string()?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
        "icon_tiles" => out.icon_tiles = cur.parse_bool()?,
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
        "secondary_docks" => out.secondary_docks = cur.parse_bool()?,
        "dock_position" => out.dock_position = DockEdge::from_str_lossy(&cur.parse_string()?),
        "separate_spaces" => out.separate_spaces = cur.parse_bool()?,
        "show_apps_launcher" => out.show_apps_launcher = cur.parse_bool()?,
        "window_animation_style" => {
            *saw_window_animation_style = true;
            out.window_animation_style =
                WindowAnimationStyle::from_str_lossy(&cur.parse_string()?);
        }
        "glass_effect_style" => {
            out.glass_effect_style = GlassEffectStyle::from_str_lossy(&cur.parse_string()?);
        }
        "glass_blur_strength" => {
            out.glass_blur_strength = cur
                .parse_u32()?
                .clamp(MIN_GLASS_BLUR_STRENGTH, MAX_GLASS_BLUR_STRENGTH);
        }
        "launchpad_fullscreen" => out.launchpad_fullscreen = cur.parse_bool()?,
        "launchpad_columns" => {
            out.launchpad_columns = cur
                .parse_u32()?
                .clamp(MIN_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_COLUMNS);
        }
        "launchpad_rows" => {
            out.launchpad_rows = cur
                .parse_u32()?
                .clamp(MIN_LAUNCHPAD_ROWS, MAX_LAUNCHPAD_ROWS);
        }
        "menubar_tray_spacing_dip" => {
            out.menubar_tray_spacing_dip = cur
                .parse_u32()?
                .clamp(MIN_MENUBAR_TRAY_SPACING_DIP, MAX_MENUBAR_TRAY_SPACING_DIP);
        }
        "menubar_tray_hover_bg" => out.menubar_tray_hover_bg = cur.parse_bool()?,
        "menubar_frosted_bar" => out.menubar_frosted_bar = cur.parse_bool()?,
        "reserve_menubar_workarea" => out.reserve_menubar_workarea = cur.parse_bool()?,
        "reserve_dock_workarea" => out.reserve_dock_workarea = cur.parse_bool()?,
        "glass_refraction_strength" => {
            out.glass_refraction_strength = cur
                .parse_u32()?
                .clamp(MIN_GLASS_REFRACTION_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH);
        }
        "game_mode" => out.game_mode = cur.parse_bool()?,
        _ => cur.skip_unknown_value()?,
    }
    Ok(())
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
    let mut saw_window_animation_style = false;
    let mut saw_genie_enabled = false;
    if cur.peek() == Some(b'}') {
        return Ok(out.normalized());
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        apply_decoded_setting_field(
            &mut cur,
            key.as_str(),
            &mut out,
            &mut saw_window_animation_style,
            &mut saw_genie_enabled,
        )?;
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
    if !saw_window_animation_style && saw_genie_enabled {
        out.window_animation_style = if out.genie_enabled {
            WindowAnimationStyle::Genie
        } else {
            WindowAnimationStyle::Off
        };
    }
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
                // - v7 -> v8: enable MenuBar tray hover focus highlight (`true`) by default.
                if settings.schema_version < 2 {
                    settings.dock_auto_hide = false;
                }
                if settings.schema_version < 3 {
                    settings.dodge_maximized = true;
                }
                if settings.schema_version < 8 {
                    settings.menubar_tray_hover_bg = DEFAULT_MENUBAR_TRAY_HOVER_BG;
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

    /// Updates `genie_enabled` (synchronizing `window_animation_style`) and atomically saves to disk.
    pub fn set_genie_enabled(&mut self, enabled: bool) -> Result<()> {
        self.settings.genie_enabled = enabled;
        if !enabled {
            self.settings.window_animation_style = WindowAnimationStyle::Off;
        } else if self.settings.window_animation_style == WindowAnimationStyle::Off {
            self.settings.window_animation_style = WindowAnimationStyle::Genie;
        }
        self.save()
    }

    /// Updates `window_animation_style` (synchronizing `genie_enabled`) and atomically saves to disk.
    pub fn set_window_animation_style(&mut self, style: WindowAnimationStyle) -> Result<()> {
        self.settings.window_animation_style = style;
        self.settings.genie_enabled = style != WindowAnimationStyle::Off;
        self.save()
    }

    /// Updates `glass_effect_style` and atomically saves to disk.
    pub fn set_glass_effect_style(&mut self, style: GlassEffectStyle) -> Result<()> {
        self.settings.glass_effect_style = style;
        self.save()
    }

    /// Updates `glass_blur_strength` (clamped `25..=150`) and atomically saves to disk.
    pub fn set_glass_blur_strength(&mut self, strength: u32) -> Result<()> {
        self.settings.glass_blur_strength =
            strength.clamp(MIN_GLASS_BLUR_STRENGTH, MAX_GLASS_BLUR_STRENGTH);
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

    /// Updates `launchpad_fullscreen` (`true` = classic fullscreen Launchpad, `false` = compact card).
    pub fn set_launchpad_fullscreen(&mut self, fullscreen: bool) -> Result<()> {
        self.settings.launchpad_fullscreen = fullscreen;
        self.save()
    }

    /// Updates fullscreen Launchpad grid dimensions `(columns, rows)` clamped to valid bounds.
    pub fn set_launchpad_grid(&mut self, columns: u32, rows: u32) -> Result<()> {
        self.settings.launchpad_columns =
            columns.clamp(MIN_LAUNCHPAD_COLUMNS, MAX_LAUNCHPAD_COLUMNS);
        self.settings.launchpad_rows = rows.clamp(MIN_LAUNCHPAD_ROWS, MAX_LAUNCHPAD_ROWS);
        self.save()
    }

    /// Updates `menubar_tray_spacing_dip` (clamped `1..=14`) and atomically saves to disk.
    pub fn set_menubar_tray_spacing_dip(&mut self, spacing_dip: u32) -> Result<()> {
        self.settings.menubar_tray_spacing_dip =
            spacing_dip.clamp(MIN_MENUBAR_TRAY_SPACING_DIP, MAX_MENUBAR_TRAY_SPACING_DIP);
        self.save()
    }

    /// Updates `menubar_tray_hover_bg` and atomically saves to disk.
    pub fn set_menubar_tray_hover_bg(&mut self, enabled: bool) -> Result<()> {
        self.settings.menubar_tray_hover_bg = enabled;
        self.save()
    }

    /// Updates `menubar_frosted_bar` and atomically saves to disk.
    pub fn set_menubar_frosted_bar(&mut self, frosted: bool) -> Result<()> {
        self.settings.menubar_frosted_bar = frosted;
        self.save()
    }

    /// Updates `reserve_menubar_workarea` and atomically saves to disk.
    pub fn set_reserve_menubar_workarea(&mut self, reserve: bool) -> Result<()> {
        self.settings.reserve_menubar_workarea = reserve;
        self.save()
    }

    /// Updates `reserve_dock_workarea` and atomically saves to disk.
    pub fn set_reserve_dock_workarea(&mut self, reserve: bool) -> Result<()> {
        self.settings.reserve_dock_workarea = reserve;
        self.save()
    }

    /// Updates `glass_refraction_strength` (clamped `0..=150`) and atomically saves to disk.
    pub fn set_glass_refraction_strength(&mut self, strength: u32) -> Result<()> {
        self.settings.glass_refraction_strength =
            strength.clamp(MIN_GLASS_REFRACTION_STRENGTH, MAX_GLASS_REFRACTION_STRENGTH);
        self.save()
    }

    /// Updates `dodge_maximized` and atomically saves to disk.
    pub fn set_dodge_maximized(&mut self, enabled: bool) -> Result<()> {
        self.settings.dodge_maximized = enabled;
        self.save()
    }

    /// Updates `game_mode` and atomically saves to disk.
    pub fn set_game_mode(&mut self, enabled: bool) -> Result<()> {
        self.settings.game_mode = enabled;
        self.save()
    }

    /// Resets visual and shell preferences back to defaults while preserving `language`.
    pub fn reset_to_defaults_preserving_language(&mut self) -> Result<()> {
        let lang = self.settings.language.clone();
        let mut next = ShellSettings::default();
        if !lang.trim().is_empty() {
            next.language = lang;
        }
        self.settings = next.normalized();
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
