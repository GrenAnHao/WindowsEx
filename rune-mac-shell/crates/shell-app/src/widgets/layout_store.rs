//! Persistent widget layout JSON (`%APPDATA%\rune-mac-shell\widgets_layout.json`), first-boot
//! 4-card + 1-Smart-Stack + 4-Accessory default seeding, and all 10 built-in `.rn` script seeding.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_widget_ir::{WidgetAppearancePolicy, WidgetRenderMode, WidgetSize};
use shell_widgets::builtin_widgets;

const CURRENT_LAYOUT_SCHEMA_VERSION: u32 = 3;
const BUILTIN_SEED_VERSION: u32 = 8;
const SEED_VERSION_FILENAME: &str = ".builtin_seed_version";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWidgetItem {
    pub instance_id: u64,
    pub widget_id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedWidgetCard {
    pub card_id: u64,
    pub x_dip: f32,
    pub y_dip: f32,
    pub size: WidgetSize,
    #[serde(default)]
    pub mode_override: Option<WidgetRenderMode>,
    #[serde(default = "default_true")]
    pub smart_rotate_enabled: bool,
    #[serde(default)]
    pub active_index: usize,
    pub entries: Vec<PersistedWidgetItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedAccessorySlot {
    pub instance_id: u64,
    pub widget_id: String,
    pub size: WidgetSize,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetsLayoutFile {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub appearance_policy: WidgetAppearancePolicy,
    #[serde(default = "default_true")]
    pub show_desktop_widgets: bool,
    #[serde(default)]
    pub aod_mode: bool,
    #[serde(default)]
    pub cards: Vec<PersistedWidgetCard>,
    #[serde(default)]
    pub accessory_slots: Vec<PersistedAccessorySlot>,
}

impl Default for WidgetsLayoutFile {
    fn default() -> Self {
        default_first_boot_layout()
    }
}

/// Resolves `(layout_json_path, scripts_dir, kv_dir)` under `%APPDATA%\rune-mac-shell`.
pub fn resolve_widget_data_dirs() -> (PathBuf, PathBuf, PathBuf) {
    let base = std::env::var_os("APPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("rune-mac-shell");
    (
        base.join("widgets_layout.json"),
        base.join("widgets"),
        base.join("widgets_kv"),
    )
}

/// First-boot default desktop layout:
/// **4 cards (including 1 Smart Stack)** respecting the `180 DIP` grid from `(24, 44)` with
/// `15 DIP` clearance, plus 4 Notification Center `AccRect` Accessory slots (`clock_calendar`,
/// `weather_air`, `batteries_devices`, `system_pulse`).
pub fn default_first_boot_layout() -> WidgetsLayoutFile {
    WidgetsLayoutFile {
        schema_version: CURRENT_LAYOUT_SCHEMA_VERSION,
        appearance_policy: WidgetAppearancePolicy::AlwaysFullColor,
        show_desktop_widgets: true,
        aod_mode: false,
        cards: vec![
            PersistedWidgetCard {
                card_id: 1,
                x_dip: 24.0,
                y_dip: 44.0,
                size: WidgetSize::Small,
                mode_override: None,
                smart_rotate_enabled: true,
                active_index: 0,
                entries: vec![
                    PersistedWidgetItem {
                        instance_id: 101,
                        widget_id: "clock_calendar".to_string(),
                        enabled: true,
                        settings: BTreeMap::new(),
                    },
                    PersistedWidgetItem {
                        instance_id: 102,
                        widget_id: "focus_pomodoro".to_string(),
                        enabled: true,
                        settings: BTreeMap::new(),
                    },
                ],
            },
            PersistedWidgetCard {
                card_id: 2,
                x_dip: 204.0,
                y_dip: 44.0,
                size: WidgetSize::Medium,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 103,
                    widget_id: "weather_air".to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            },
            PersistedWidgetCard {
                card_id: 3,
                x_dip: 24.0,
                y_dip: 224.0,
                size: WidgetSize::Small,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 104,
                    widget_id: "batteries_devices".to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            },
            PersistedWidgetCard {
                card_id: 4,
                x_dip: 204.0,
                y_dip: 224.0,
                size: WidgetSize::Medium,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 105,
                    widget_id: "system_pulse".to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            },
        ],
        accessory_slots: vec![
            PersistedAccessorySlot {
                instance_id: 201,
                widget_id: "clock_calendar".to_string(),
                size: WidgetSize::AccRect,
                settings: BTreeMap::new(),
            },
            PersistedAccessorySlot {
                instance_id: 202,
                widget_id: "weather_air".to_string(),
                size: WidgetSize::AccRect,
                settings: BTreeMap::new(),
            },
            PersistedAccessorySlot {
                instance_id: 203,
                widget_id: "batteries_devices".to_string(),
                size: WidgetSize::AccRect,
                settings: BTreeMap::new(),
            },
            PersistedAccessorySlot {
                instance_id: 204,
                widget_id: "system_pulse".to_string(),
                size: WidgetSize::AccRect,
                settings: BTreeMap::new(),
            },
        ],
    }
}

/// Seeds all 10 built-in `.rn` widget scripts into `scripts_dir` when missing on disk, and
/// upgrades already-seeded built-in scripts when [`BUILTIN_SEED_VERSION`] advances.
pub fn ensure_builtin_scripts_seeded(scripts_dir: &Path) {
    if let Err(err) = fs::create_dir_all(scripts_dir) {
        eprintln!("[shell-app] widgets create_dir_all failed: {err}");
        return;
    }
    let version_path = scripts_dir.join(SEED_VERSION_FILENAME);
    let current_ver = fs::read_to_string(&version_path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let force_upgrade = current_ver < BUILTIN_SEED_VERSION;

    for spec in builtin_widgets() {
        let dest = scripts_dir.join(format!("{}.rn", spec.id));
        if (force_upgrade || !dest.exists())
            && let Err(err) = fs::write(&dest, spec.source)
        {
            eprintln!("[shell-app] seed widget script {} failed: {err}", spec.id);
        }
    }

    if force_upgrade {
        let _ = fs::write(&version_path, BUILTIN_SEED_VERSION.to_string());
    }
}

/// Resolves on-disk `.rn` script path for `widget_id`.
pub fn script_path_for(scripts_dir: &Path, widget_id: &str) -> PathBuf {
    let trimmed = widget_id.trim();
    if trimmed.ends_with(".rn") {
        scripts_dir.join(trimmed)
    } else {
        scripts_dir.join(format!("{trimmed}.rn"))
    }
}

/// Loads `widgets_layout.json`, migrates legacy `schema_version < 2` layouts to
/// `AlwaysFullColor`, or creates and persists [`default_first_boot_layout`] if absent.
pub fn load_or_init_layout(path: &Path) -> WidgetsLayoutFile {
    if let Ok(raw) = fs::read_to_string(path)
        && let Ok(mut parsed) = serde_json::from_str::<WidgetsLayoutFile>(&raw)
        && (!parsed.cards.is_empty() || !parsed.accessory_slots.is_empty())
    {
        if parsed.schema_version < CURRENT_LAYOUT_SCHEMA_VERSION {
            if parsed.schema_version < 2 && parsed.appearance_policy == WidgetAppearancePolicy::Auto
            {
                parsed.appearance_policy = WidgetAppearancePolicy::AlwaysFullColor;
            }
            if parsed
                .accessory_slots
                .iter()
                .any(|s| matches!(s.size, WidgetSize::AccCorner | WidgetSize::AccInline))
            {
                parsed.accessory_slots = default_first_boot_layout().accessory_slots;
            }
            parsed.schema_version = CURRENT_LAYOUT_SCHEMA_VERSION;
            let _ = save_layout_atomic(path, &parsed);
        }
        return parsed;
    }
    let layout = default_first_boot_layout();
    let _ = save_layout_atomic(path, &layout);
    layout
}

/// Atomically writes `widgets_layout.json` via temporary staging file + rename.
pub fn save_layout_atomic(path: &Path, layout: &WidgetsLayoutFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(layout)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, serialized)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_migrates_v0_auto_layout_to_full_color_once() {
        let dir = std::env::temp_dir().join(format!(
            "rune-widget-layout-migrate-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("widgets_layout.json");

        let mut legacy = default_first_boot_layout();
        legacy.schema_version = 0;
        legacy.appearance_policy = WidgetAppearancePolicy::Auto;
        legacy.accessory_slots[1].size = WidgetSize::AccCorner;
        legacy.accessory_slots[2].size = WidgetSize::AccInline;
        save_layout_atomic(&path, &legacy).unwrap();

        let loaded = load_or_init_layout(&path);
        assert_eq!(loaded.schema_version, CURRENT_LAYOUT_SCHEMA_VERSION);
        assert_eq!(loaded.appearance_policy, WidgetAppearancePolicy::AlwaysFullColor);
        assert!(loaded.accessory_slots.iter().all(|s| s.size == WidgetSize::AccRect));

        // Once migrated to schema v2, an explicit user switch back to `Auto` must be preserved.
        let mut explicit_auto = loaded;
        explicit_auto.appearance_policy = WidgetAppearancePolicy::Auto;
        save_layout_atomic(&path, &explicit_auto).unwrap();
        let reloaded = load_or_init_layout(&path);
        assert_eq!(reloaded.appearance_policy, WidgetAppearancePolicy::Auto);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_builtin_scripts_upgrades_stale_builtins_and_keeps_custom_scripts() {
        let dir = std::env::temp_dir().join(format!(
            "rune-widget-seed-upgrade-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let stale_builtin = dir.join("batteries_devices.rn");
        let custom_script = dir.join("my_custom.rn");
        fs::write(&stale_builtin, "// stale v1 builtin").unwrap();
        fs::write(&custom_script, "// user custom script").unwrap();

        ensure_builtin_scripts_seeded(&dir);

        let upgraded = fs::read_to_string(&stale_builtin).unwrap();
        assert_ne!(upgraded, "// stale v1 builtin");
        assert!(upgraded.contains("batteries_devices"));
        assert_eq!(
            fs::read_to_string(&custom_script).unwrap(),
            "// user custom script"
        );
        assert_eq!(
            fs::read_to_string(dir.join(SEED_VERSION_FILENAME)).unwrap(),
            BUILTIN_SEED_VERSION.to_string()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_item_settings_and_preserves_auto_policy_from_v2_to_v3() {
        let dir = std::env::temp_dir().join(format!(
            "rune-widget-layout-v3-settings-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("widgets_layout.json");

        let mut layout = default_first_boot_layout();
        layout.schema_version = 2;
        layout.appearance_policy = WidgetAppearancePolicy::Auto;
        if let Some(item) = layout.cards.first_mut().and_then(|c| c.entries.first_mut()) {
            item.settings
                .insert("location_mode".to_string(), "manual".to_string());
            item.settings.insert("city".to_string(), "京都".to_string());
            item.settings
                .insert("lat".to_string(), "35.0116".to_string());
            item.settings
                .insert("lon".to_string(), "135.7681".to_string());
        }
        save_layout_atomic(&path, &layout).unwrap();

        let loaded = load_or_init_layout(&path);
        assert_eq!(loaded.schema_version, CURRENT_LAYOUT_SCHEMA_VERSION);
        assert_eq!(loaded.appearance_policy, WidgetAppearancePolicy::Auto);
        let first = &loaded.cards[0].entries[0];
        assert_eq!(
            first.settings.get("city").map(String::as_str),
            Some("京都")
        );
        assert_eq!(
            first.settings.get("lat").map(String::as_str),
            Some("35.0116")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
