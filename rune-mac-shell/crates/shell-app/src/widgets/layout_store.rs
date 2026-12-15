//! Persistent widget layout JSON (`%APPDATA%\rune-mac-shell\widgets_layout.json`), first-boot
//! 4-card + 1-Smart-Stack + 4-Accessory default seeding, and all 10 built-in `.rn` script seeding.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_widget_ir::{WidgetAppearancePolicy, WidgetRenderMode, WidgetSize};
use shell_widgets::builtin_widgets;
use shell_win32::DisplayDescriptor;

const CURRENT_LAYOUT_SCHEMA_VERSION: u32 = 4;
const BUILTIN_SEED_VERSION: u32 = 16;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_key: Option<String>,
    #[serde(default)]
    pub mode_override: Option<WidgetRenderMode>,
    #[serde(default = "default_true")]
    pub smart_rotate_enabled: bool,
    #[serde(default)]
    pub active_index: usize,
    pub entries: Vec<PersistedWidgetItem>,
}

impl PersistedWidgetCard {
    /// Returns `true` when this card is assigned to the primary display (`None` or `"primary"`).
    #[inline]
    pub fn is_primary_monitor(&self) -> bool {
        is_primary_monitor_key(self.monitor_key.as_deref())
    }
}

/// Returns `true` when `monitor_key` designates the primary display.
#[inline]
pub fn is_primary_monitor_key(monitor_key: Option<&str>) -> bool {
    matches!(monitor_key, None | Some("") | Some("primary"))
}

/// Computes the persisted `monitor_key` for `desc` (`None` for primary; `"sec:ox:oy:w:h"` for secondary).
pub fn monitor_key_for_descriptor(desc: &DisplayDescriptor) -> Option<String> {
    if desc.is_primary {
        None
    } else {
        Some(format!(
            "sec:{}:{}:{}:{}",
            desc.metrics.origin_phys.0,
            desc.metrics.origin_phys.1,
            desc.metrics.size_phys.0,
            desc.metrics.size_phys.1,
        ))
    }
}

fn parse_sec_monitor_key(key: &str) -> Option<(i32, i32, i32, i32)> {
    let rest = key.strip_prefix("sec:")?;
    let mut it = rest.split(':');
    let ox = it.next()?.parse::<i32>().ok()?;
    let oy = it.next()?.parse::<i32>().ok()?;
    let w = it.next()?.parse::<i32>().ok()?;
    let h = it.next()?.parse::<i32>().ok()?;
    Some((ox, oy, w, h))
}

fn secondary_direction_bucket(ox: i32, oy: i32) -> (i8, i8) {
    (ox.signum() as i8, oy.signum() as i8)
}

/// Resolves which currently connected `HMONITOR` owns a card with `monitor_key`.
///
/// Returns `None` when the card belongs to a secondary monitor that is currently unplugged,
/// ensuring unplugged secondary cards remain untouched in `widgets_layout.json` without
/// polluting the primary display.
pub fn resolve_monitor_id_for_card_key(
    monitor_key: Option<&str>,
    displays: &[DisplayDescriptor],
    primary_id: isize,
) -> Option<isize> {
    if is_primary_monitor_key(monitor_key) {
        return displays
            .iter()
            .find(|d| d.is_primary)
            .map(|d| d.hmonitor)
            .or_else(|| (primary_id != 0).then_some(primary_id))
            .or_else(|| displays.first().map(|d| d.hmonitor))
            .or(Some(0));
    }
    let key = monitor_key?;
    let secondaries: Vec<&DisplayDescriptor> = displays.iter().filter(|d| !d.is_primary).collect();
    if secondaries.is_empty() {
        return None;
    }
    if let Some(exact) = secondaries
        .iter()
        .find(|d| monitor_key_for_descriptor(d).as_deref() == Some(key))
    {
        return Some(exact.hmonitor);
    }
    let (ox, oy, _, _) = parse_sec_monitor_key(key)?;
    if let Some(same_origin) = secondaries
        .iter()
        .find(|d| d.metrics.origin_phys == (ox, oy))
    {
        return Some(same_origin.hmonitor);
    }
    let target_bucket = secondary_direction_bucket(ox, oy);
    let mut bucket_matches = secondaries.iter().filter(|d| {
        secondary_direction_bucket(d.metrics.origin_phys.0, d.metrics.origin_phys.1)
            == target_bucket
    });
    let first = bucket_matches.next()?;
    if bucket_matches.next().is_none() {
        Some(first.hmonitor)
    } else {
        None
    }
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
                monitor_key: None,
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
                monitor_key: None,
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
                monitor_key: None,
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
                monitor_key: None,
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
    let force_reseed = current_ver != BUILTIN_SEED_VERSION;
    let mut all_seeded = true;

    for spec in builtin_widgets() {
        let dest = scripts_dir.join(format!("{}.rn", spec.id));
        if force_reseed || !dest.exists() {
            let fallback_name = format!("{}.rn", spec.id);
            if let Err(err) =
                shell_win32::atomic_write_text_file(&dest, spec.source, &fallback_name)
            {
                all_seeded = false;
                eprintln!("[shell-app] seed widget script {} failed: {err}", spec.id);
            }
        }
    }

    if force_reseed && all_seeded {
        let _ = shell_win32::atomic_write_text_file(
            &version_path,
            &BUILTIN_SEED_VERSION.to_string(),
            SEED_VERSION_FILENAME,
        );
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
#[allow(dead_code)]
pub fn load_or_init_layout(path: &Path) -> WidgetsLayoutFile {
    load_or_init_layout_with_legacy_grid_flag(path).0
}

/// Loads `widgets_layout.json` and reconciles desktop card positions against `work_area_dip`
/// (including one-time `schema_version < 4` migration of right-clamped clusters onto the symmetric
/// `24 DIP` right-origin lattice), persisting atomically when coordinates or schema change.
pub fn load_or_init_layout_for_work_area(
    path: &Path,
    work_area_dip: [f32; 4],
) -> WidgetsLayoutFile {
    let (mut layout, migrate_legacy_right) = load_or_init_layout_with_legacy_grid_flag(path);
    if reconcile_layout_cards_for_work_area(
        &mut layout,
        None,
        work_area_dip,
        migrate_legacy_right,
    ) {
        let _ = save_layout_atomic(path, &layout);
    }
    layout
}

/// Reconciles primary-display cards in `layout.cards` against `work_area_dip` (preserving
/// right-edge anchoring across `prev_work_area` DPI/resolution transitions and preventing overlap
/// on screen shrink) without disturbing cards assigned to secondary displays.
pub fn reconcile_layout_cards_for_work_area(
    layout: &mut WidgetsLayoutFile,
    prev_work_area: Option<[f32; 4]>,
    work_area_dip: [f32; 4],
    migrate_legacy_right_clamped: bool,
) -> bool {
    reconcile_layout_cards_where(
        layout,
        PersistedWidgetCard::is_primary_monitor,
        prev_work_area,
        work_area_dip,
        migrate_legacy_right_clamped,
    )
}

/// Reconciles the subset of `layout.cards` matching `predicate` (e.g., one specific monitor)
/// against that monitor's `work_area_dip`.
pub fn reconcile_layout_cards_where<F>(
    layout: &mut WidgetsLayoutFile,
    mut predicate: F,
    prev_work_area: Option<[f32; 4]>,
    work_area_dip: [f32; 4],
    migrate_legacy_right_clamped: bool,
) -> bool
where
    F: FnMut(&PersistedWidgetCard) -> bool,
{
    let mut rects: Vec<(u64, f32, f32, WidgetSize)> = layout
        .cards
        .iter()
        .filter(|c| predicate(c))
        .map(|c| (c.card_id, c.x_dip, c.y_dip, c.size))
        .collect();
    if rects.is_empty() {
        return false;
    }
    if !shell_ui::widget_renderer::reconcile_cards_to_work_area(
        &mut rects,
        prev_work_area,
        work_area_dip,
        migrate_legacy_right_clamped,
    ) {
        return false;
    }
    for (cid, nx, ny, _) in rects {
        if let Some(p) = layout.cards.iter_mut().find(|c| c.card_id == cid) {
            p.x_dip = nx;
            p.y_dip = ny;
        }
    }
    true
}

fn load_or_init_layout_with_legacy_grid_flag(path: &Path) -> (WidgetsLayoutFile, bool) {
    if let Ok(raw) = fs::read_to_string(path)
        && let Ok(mut parsed) = serde_json::from_str::<WidgetsLayoutFile>(&raw)
        && (!parsed.cards.is_empty() || !parsed.accessory_slots.is_empty())
    {
        let was_pre_v4 = parsed.schema_version < 4;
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
        return (parsed, was_pre_v4);
    }
    let layout = default_first_boot_layout();
    let _ = save_layout_atomic(path, &layout);
    (layout, false)
}

/// Atomically writes `widgets_layout.json` via unique temp file and `MoveFileExW`.
pub fn save_layout_atomic(path: &Path, layout: &WidgetsLayoutFile) -> std::io::Result<()> {
    let serialized = serde_json::to_string_pretty(layout)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    shell_win32::atomic_write_text_file(path, &serialized, "widgets_layout.json")
        .map_err(|e| std::io::Error::other(e.to_string()))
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

    #[test]
    fn migrates_v3_right_clamped_layout_on_2k_150_dpi_to_24dip_right_margin() {
        let dir = std::env::temp_dir().join(format!(
            "rune-widget-layout-v4-2k150-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("widgets_layout.json");

        let work_2k_150 = [0.0, 0.0, 2560.0 / 1.5, 1600.0 / 1.5];
        let mut legacy = default_first_boot_layout();
        legacy.schema_version = 3;
        legacy.cards[0].x_dip = 1464.0;
        legacy.cards[0].y_dip = 44.0;
        legacy.cards[0].size = WidgetSize::Small;
        legacy.cards[1].x_dip = 1104.0;
        legacy.cards[1].y_dip = 44.0;
        legacy.cards[1].size = WidgetSize::Large;
        legacy.cards[2].x_dip = 1464.0;
        legacy.cards[2].y_dip = 224.0;
        legacy.cards[2].size = WidgetSize::Small;
        legacy.cards[3].x_dip = 744.0;
        legacy.cards[3].y_dip = 44.0;
        legacy.cards[3].size = WidgetSize::Medium;
        save_layout_atomic(&path, &legacy).unwrap();

        let loaded = load_or_init_layout_for_work_area(&path, work_2k_150);
        assert_eq!(loaded.schema_version, CURRENT_LAYOUT_SCHEMA_VERSION);
        let right_margin = work_2k_150[2] - (loaded.cards[0].x_dip + 164.0);
        assert!(
            (right_margin - 24.0).abs() < 0.05,
            "expected 24 DIP right margin, got {right_margin}"
        );
        assert!((loaded.cards[2].x_dip - loaded.cards[0].x_dip).abs() < 0.05);
        assert!((loaded.cards[0].x_dip - (loaded.cards[1].x_dip + 344.0) - 16.0).abs() < 0.05);
        assert!((loaded.cards[1].x_dip - (loaded.cards[3].x_dip + 344.0) - 16.0).abs() < 0.05);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_builtin_scripts_reseeds_on_downgrade_and_handles_concurrent_atomic_saves() {
        let dir = std::env::temp_dir().join(format!("rune-widget-reseed-conc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(SEED_VERSION_FILENAME), (BUILTIN_SEED_VERSION + 99).to_string()).unwrap();
        fs::write(dir.join("weather_air.rn"), "// newer incompatible script").unwrap();
        ensure_builtin_scripts_seeded(&dir);
        let reseeded = fs::read_to_string(dir.join("weather_air.rn")).unwrap();
        assert!(reseeded.contains("reduce_transparency"), "downgrade reseed must overwrite newer script");
        assert_eq!(fs::read_to_string(dir.join(SEED_VERSION_FILENAME)).unwrap(), BUILTIN_SEED_VERSION.to_string());

        let path = std::sync::Arc::new(dir.join("widgets_layout.json"));
        let layout = std::sync::Arc::new(default_first_boot_layout());
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let p = path.clone();
                let l = layout.clone();
                std::thread::spawn(move || save_layout_atomic(&p, &l))
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        let reloaded = fs::read_to_string(&*path).unwrap();
        assert!(reloaded.contains("weather_air"));
        let _ = fs::remove_dir_all(&dir);
    }
}
