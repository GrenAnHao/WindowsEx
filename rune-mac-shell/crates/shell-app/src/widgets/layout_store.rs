//! Persistent widget layout JSON (`widgets_layout.json`) and built-in `.rn` script seeding.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_widget_ir::{WidgetAppearancePolicy, WidgetRenderMode, WidgetSize};
use shell_widgets::builtin_widgets;
use shell_win32::DisplayDescriptor;

const CURRENT_LAYOUT_SCHEMA_VERSION: u32 = 4;
const BUILTIN_SEED_VERSION: u32 = 17;
const SEED_VERSION_FILENAME: &str = ".builtin_seed_version";

fn default_true() -> bool { true }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWidgetItem {
    pub instance_id: u64, pub widget_id: String,
    #[serde(default = "default_true")] pub enabled: bool,
    #[serde(default)] pub settings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersistedWidgetCard {
    pub card_id: u64, pub x_dip: f32, pub y_dip: f32, pub size: WidgetSize,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub monitor_key: Option<String>,
    #[serde(default)] pub mode_override: Option<WidgetRenderMode>,
    #[serde(default = "default_true")] pub smart_rotate_enabled: bool,
    #[serde(default)] pub active_index: usize,
    pub entries: Vec<PersistedWidgetItem>,
}

impl PersistedWidgetCard {
    #[inline] pub fn is_primary_monitor(&self) -> bool { is_primary_monitor_key(self.monitor_key.as_deref()) }

    pub fn effective_active_index(&self) -> Option<usize> {
        if self.entries.is_empty() { return None; }
        let raw = self.active_index % self.entries.len();
        if self.entries.get(raw).is_some_and(|e| e.enabled) { return Some(raw); }
        self.entries.iter().enumerate().skip(raw + 1).chain(self.entries.iter().enumerate().take(raw))
            .find_map(|(i, e)| e.enabled.then_some(i)).or(Some(0))
    }

    pub fn effective_active_entry(&self) -> Option<&PersistedWidgetItem> { self.effective_active_index().and_then(|i| self.entries.get(i)) }
}

#[inline] pub fn is_primary_monitor_key(monitor_key: Option<&str>) -> bool { matches!(monitor_key, None | Some("") | Some("primary")) }

pub fn monitor_key_for_descriptor(desc: &DisplayDescriptor) -> Option<String> {
    (!desc.is_primary).then(|| format!("sec:{}:{}:{}:{}", desc.metrics.origin_phys.0, desc.metrics.origin_phys.1, desc.metrics.size_phys.0, desc.metrics.size_phys.1))
}

fn parse_sec_monitor_key(key: &str) -> Option<(i32, i32, i32, i32)> {
    let mut it = key.strip_prefix("sec:")?.split(':');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

#[inline] fn secondary_direction_bucket(ox: i32, oy: i32) -> (i8, i8) { (ox.signum() as i8, oy.signum() as i8) }

pub fn resolve_monitor_id_for_card_key(monitor_key: Option<&str>, displays: &[DisplayDescriptor], primary_id: isize) -> Option<isize> {
    if is_primary_monitor_key(monitor_key) {
        return displays.iter().find(|d| d.is_primary).map(|d| d.hmonitor)
            .or_else(|| (primary_id != 0).then_some(primary_id)).or_else(|| displays.first().map(|d| d.hmonitor)).or(Some(0));
    }
    let key = monitor_key?;
    let secondaries: Vec<&DisplayDescriptor> = displays.iter().filter(|d| !d.is_primary).collect();
    if secondaries.is_empty() { return None; }
    if let Some(exact) = secondaries.iter().find(|d| monitor_key_for_descriptor(d).as_deref() == Some(key)) { return Some(exact.hmonitor); }
    let (ox, oy, _, _) = parse_sec_monitor_key(key)?;
    if let Some(same_origin) = secondaries.iter().find(|d| d.metrics.origin_phys == (ox, oy)) { return Some(same_origin.hmonitor); }
    let bucket = secondary_direction_bucket(ox, oy);
    let mut matches = secondaries.iter().filter(|d| secondary_direction_bucket(d.metrics.origin_phys.0, d.metrics.origin_phys.1) == bucket);
    let first = matches.next()?;
    matches.next().is_none().then_some(first.hmonitor)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedAccessorySlot {
    pub instance_id: u64, pub widget_id: String, pub size: WidgetSize,
    #[serde(default)] pub settings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WidgetsLayoutFile {
    #[serde(default)] pub schema_version: u32,
    #[serde(default)] pub appearance_policy: WidgetAppearancePolicy,
    #[serde(default = "default_true")] pub show_desktop_widgets: bool,
    #[serde(default)] pub aod_mode: bool,
    #[serde(default)] pub cards: Vec<PersistedWidgetCard>,
    #[serde(default)] pub accessory_slots: Vec<PersistedAccessorySlot>,
}

impl Default for WidgetsLayoutFile { fn default() -> Self { default_first_boot_layout() } }

pub fn resolve_widget_data_dirs() -> (PathBuf, PathBuf, PathBuf) {
    let base = std::env::var_os("APPDATA").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("rune-mac-shell");
    (base.join("widgets_layout.json"), base.join("widgets"), base.join("widgets_kv"))
}

fn persisted_item(instance_id: u64, widget_id: &str) -> PersistedWidgetItem {
    PersistedWidgetItem { instance_id, widget_id: widget_id.into(), enabled: true, settings: BTreeMap::new() }
}

pub fn default_first_boot_layout() -> WidgetsLayoutFile {
    let card = |card_id, x_dip, y_dip, size, smart_rotate_enabled, entries| PersistedWidgetCard {
        card_id, x_dip, y_dip, size, monitor_key: None, mode_override: None, smart_rotate_enabled, active_index: 0, entries,
    };
    let acc = |instance_id, widget_id: &str| PersistedAccessorySlot { instance_id, widget_id: widget_id.into(), size: WidgetSize::AccRect, settings: BTreeMap::new() };
    WidgetsLayoutFile {
        schema_version: CURRENT_LAYOUT_SCHEMA_VERSION, appearance_policy: WidgetAppearancePolicy::AlwaysFullColor,
        show_desktop_widgets: true, aod_mode: false,
        cards: vec![
            card(1, 24.0, 44.0, WidgetSize::Small, true, vec![persisted_item(101, "clock_calendar"), persisted_item(102, "focus_pomodoro")]),
            card(2, 204.0, 44.0, WidgetSize::Medium, false, vec![persisted_item(103, "weather_air")]),
            card(3, 24.0, 224.0, WidgetSize::Small, false, vec![persisted_item(104, "batteries_devices")]),
            card(4, 204.0, 224.0, WidgetSize::Medium, false, vec![persisted_item(105, "system_pulse")]),
        ],
        accessory_slots: vec![acc(201, "clock_calendar"), acc(202, "weather_air"), acc(203, "batteries_devices"), acc(204, "system_pulse")],
    }
}

pub fn ensure_builtin_scripts_seeded(scripts_dir: &Path) {
    if let Err(err) = fs::create_dir_all(scripts_dir) { eprintln!("[shell-app] widgets create_dir_all failed: {err}"); return; }
    let version_path = scripts_dir.join(SEED_VERSION_FILENAME);
    let force_reseed = fs::read_to_string(&version_path).ok().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0) != BUILTIN_SEED_VERSION;
    let mut all_seeded = true;
    for spec in builtin_widgets() {
        let name = format!("{}.rn", spec.id);
        let dest = scripts_dir.join(&name);
        if (force_reseed || !dest.exists()) && let Err(err) = shell_win32::atomic_write_text_file(&dest, spec.source, &name) {
            all_seeded = false;
            eprintln!("[shell-app] seed widget script {} failed: {err}", spec.id);
        }
    }
    if force_reseed && all_seeded { let _ = shell_win32::atomic_write_text_file(&version_path, &BUILTIN_SEED_VERSION.to_string(), SEED_VERSION_FILENAME); }
}

pub fn script_path_for(scripts_dir: &Path, widget_id: &str) -> PathBuf {
    let t = widget_id.trim();
    if t.ends_with(".rn") { scripts_dir.join(t) } else { scripts_dir.join(format!("{t}.rn")) }
}

#[allow(dead_code)]
pub fn load_or_init_layout(path: &Path) -> WidgetsLayoutFile { load_or_init_layout_with_legacy_grid_flag(path).0 }

pub fn load_or_init_layout_for_work_area(path: &Path, work_area_dip: [f32; 4]) -> WidgetsLayoutFile {
    let (mut layout, migrate_legacy_right) = load_or_init_layout_with_legacy_grid_flag(path);
    if reconcile_layout_cards_for_work_area(&mut layout, None, work_area_dip, migrate_legacy_right) { let _ = save_layout_atomic(path, &layout); }
    layout
}

pub fn reconcile_layout_cards_for_work_area(layout: &mut WidgetsLayoutFile, prev_work_area: Option<[f32; 4]>, work_area_dip: [f32; 4], migrate_legacy_right_clamped: bool) -> bool {
    reconcile_layout_cards_where(layout, PersistedWidgetCard::is_primary_monitor, prev_work_area, work_area_dip, migrate_legacy_right_clamped)
}

pub fn reconcile_layout_cards_where<F: FnMut(&PersistedWidgetCard) -> bool>(
    layout: &mut WidgetsLayoutFile, mut predicate: F, prev_work_area: Option<[f32; 4]>, work_area_dip: [f32; 4], migrate_legacy_right_clamped: bool,
) -> bool {
    let mut rects: Vec<(u64, f32, f32, WidgetSize)> = layout.cards.iter().filter(|c| predicate(c)).map(|c| (c.card_id, c.x_dip, c.y_dip, c.size)).collect();
    if rects.is_empty() || !shell_ui::widget_renderer::reconcile_cards_to_work_area(&mut rects, prev_work_area, work_area_dip, migrate_legacy_right_clamped) {
        return false;
    }
    for (cid, nx, ny, _) in rects { if let Some(p) = layout.cards.iter_mut().find(|c| c.card_id == cid) { p.x_dip = nx; p.y_dip = ny; } }
    true
}

fn load_or_init_layout_with_legacy_grid_flag(path: &Path) -> (WidgetsLayoutFile, bool) {
    if let Ok(raw) = fs::read_to_string(path)
        && let Ok(mut parsed) = serde_json::from_str::<WidgetsLayoutFile>(&raw)
        && (!parsed.cards.is_empty() || !parsed.accessory_slots.is_empty())
    {
        let was_pre_v4 = parsed.schema_version < 4;
        if parsed.schema_version < CURRENT_LAYOUT_SCHEMA_VERSION {
            if parsed.schema_version < 2 && parsed.appearance_policy == WidgetAppearancePolicy::Auto {
                parsed.appearance_policy = WidgetAppearancePolicy::AlwaysFullColor;
            }
            if parsed.accessory_slots.iter().any(|s| matches!(s.size, WidgetSize::AccCorner | WidgetSize::AccInline)) {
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

pub fn save_layout_atomic(path: &Path, layout: &WidgetsLayoutFile) -> std::io::Result<()> {
    let serialized = serde_json::to_string_pretty(layout).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    shell_win32::atomic_write_text_file(path, &serialized, "widgets_layout.json").map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_migrates_v0_auto_layout_to_full_color_once() {
        let dir = std::env::temp_dir().join(format!("rune-widget-layout-migrate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir); fs::create_dir_all(&dir).unwrap();
        let path = dir.join("widgets_layout.json");
        let mut legacy = default_first_boot_layout();
        (legacy.schema_version, legacy.appearance_policy) = (0, WidgetAppearancePolicy::Auto);
        legacy.accessory_slots[1].size = WidgetSize::AccCorner; legacy.accessory_slots[2].size = WidgetSize::AccInline;
        save_layout_atomic(&path, &legacy).unwrap();
        let loaded = load_or_init_layout(&path);
        assert_eq!((loaded.schema_version, loaded.appearance_policy), (CURRENT_LAYOUT_SCHEMA_VERSION, WidgetAppearancePolicy::AlwaysFullColor));
        assert!(loaded.accessory_slots.iter().all(|s| s.size == WidgetSize::AccRect));
        let mut explicit_auto = loaded; explicit_auto.appearance_policy = WidgetAppearancePolicy::Auto;
        save_layout_atomic(&path, &explicit_auto).unwrap();
        assert_eq!(load_or_init_layout(&path).appearance_policy, WidgetAppearancePolicy::Auto);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_builtin_scripts_upgrades_stale_builtins_and_keeps_custom_scripts() {
        let dir = std::env::temp_dir().join(format!("rune-widget-seed-upgrade-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir); fs::create_dir_all(&dir).unwrap();
        let (stale, custom) = (dir.join("batteries_devices.rn"), dir.join("my_custom.rn"));
        fs::write(&stale, "// stale v1 builtin").unwrap(); fs::write(&custom, "// user custom script").unwrap();
        ensure_builtin_scripts_seeded(&dir);
        assert!(fs::read_to_string(&stale).unwrap().contains("batteries_devices"));
        assert_eq!(fs::read_to_string(&custom).unwrap(), "// user custom script");
        assert_eq!(fs::read_to_string(dir.join(SEED_VERSION_FILENAME)).unwrap(), BUILTIN_SEED_VERSION.to_string());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn monitor_key_resolution_handles_primary_exact_and_reassigned_display() {
        let m = |h, p, ox, oy, w, hpx| DisplayDescriptor { hmonitor: h, is_primary: p, metrics: shell_win32::MonitorMetrics { origin_phys: (ox, oy), size_phys: (w, hpx), work_rect_px: (ox, oy, ox + w, oy + hpx), dpi: 96, scale: 1.0, size_dip: (w as f32, hpx as f32) } };
        let (pri, sec_r) = (m(10, true, 0, 0, 1920, 1080), m(20, false, 1920, 0, 2560, 1440));
        let key_r = monitor_key_for_descriptor(&sec_r).unwrap();
        assert_eq!(resolve_monitor_id_for_card_key(None, &[pri, sec_r], 10), Some(10));
        assert_eq!(resolve_monitor_id_for_card_key(Some(&key_r), &[pri, sec_r], 10), Some(20));
        assert_eq!(resolve_monitor_id_for_card_key(Some(&key_r), &[pri], 10), None);
        let sec_r_moved = m(30, false, 2048, 0, 1920, 1080);
        assert_eq!(resolve_monitor_id_for_card_key(Some(&key_r), &[pri, sec_r_moved], 10), Some(30));
    }

    #[test]
    fn persisted_effective_active_entry_skips_disabled_and_falls_back() {
        let card = PersistedWidgetCard {
            card_id: 9, x_dip: 24.0, y_dip: 44.0, size: WidgetSize::Small, monitor_key: None, mode_override: None, smart_rotate_enabled: false, active_index: 0,
            entries: vec![PersistedWidgetItem { enabled: false, ..persisted_item(1, "clock_calendar") }, persisted_item(2, "weather_air")],
        };
        assert_eq!(card.effective_active_entry().map(|e| e.instance_id), Some(2));
    }
}
