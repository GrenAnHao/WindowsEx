//! 3-tier typed motion specification with JSON hot-reload and `Reduce Motion` policy.
//!
//! Tier 1 (`OfficialConstants`): Authoritative Apple macOS HIG / AppKit documented constants.
//! Tier 2 (`MeasuredDefaults`): Screen-measured Sequoia / Tahoe defaults, explicitly overridable
//! via JSON configuration.
//! Tier 3 (`ShellMotionTunables`): Observational shell transitions converged into one typed struct.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::optical_lab::ComponentTuningSpec;

/// Behavior of the singleton Dock when the active window on its display is maximized (`Win+↑`)
/// or Aero-Snapped flush with the bottom of the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MaximizedDockPolicy {
    /// Slide Dock away (`ζ = 1.00`) so VS Code status bars / Excel sheet tabs remain 100% uncovered;
    /// reveal on bottom-edge peek.
    #[default]
    SmartDodge,
    /// Keep resting Dock visible over maximized windows unless user Auto-Hide is active.
    AlwaysOverlay,
}

/// Critical Dock alert bounce behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BouncePolicy {
    /// No bounce (e.g., disabled via policy).
    None,
    /// Single informational bounce (`dock_bounce_informational_ms`).
    Informational,
    /// Continuous bouncing until the user activates the application.
    #[default]
    ContinuousUntilActivated,
}

/// Tier 1: Authoritative Apple macOS / AppKit documented motion constants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfficialConstants {
    /// Duration of a single informational Dock icon bounce in milliseconds (`1000ms` = 1.0s).
    pub dock_bounce_informational_ms: u32,
    /// Critical attention bounce policy (`ContinuousUntilActivated`).
    pub dock_bounce_critical: BouncePolicy,
    /// AppKit standard window resize duration per 150 DIPs of max edge delta (`0.20s`).
    pub window_resize_sec_per_150px: f32,
    /// Minimum clamped window resize animation duration in milliseconds (`120ms`).
    pub window_resize_min_ms: u32,
    /// Maximum clamped window resize animation duration in milliseconds (`450ms`).
    pub window_resize_max_ms: u32,
}

impl Default for OfficialConstants {
    fn default() -> Self {
        Self {
            dock_bounce_informational_ms: 1000,
            dock_bounce_critical: BouncePolicy::ContinuousUntilActivated,
            window_resize_sec_per_150px: 0.20,
            window_resize_min_ms: 120,
            window_resize_max_ms: 450,
        }
    }
}

/// Tier 2: Screen-measured macOS Sequoia / Tahoe motion defaults, overridable via JSON config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeasuredDefaults {
    /// Measured minimize Genie / scale transition duration in milliseconds (`495ms`).
    pub minimize_genie_ms: u32,
    /// Measured unminimize Genie / scale transition duration in milliseconds (`497ms`).
    pub unminimize_genie_ms: u32,
    /// Measured Dock auto-hide trigger dwell delay in milliseconds (`200ms`, overridable down to `0`).
    pub dock_autohide_delay_ms: u32,
    /// Measured Dock auto-hide slide duration in milliseconds (`500ms`).
    pub dock_autohide_duration_ms: u32,
    /// Sustained bottom-edge static dwell required to peek Dock over a fullscreen app (`450ms`).
    pub dock_fullscreen_peek_delay_ms: u32,
    /// Single `HSHELL_FLASH` gravity-sine attention hop duration in milliseconds (`580ms`).
    pub dock_attention_hop_ms: u32,
    /// Delay before MenuBar slides back in when leaving fullscreen (`25ms`).
    pub menubar_fullscreen_exit_delay_ms: u32,
}

impl Default for MeasuredDefaults {
    fn default() -> Self {
        Self {
            minimize_genie_ms: 495,
            unminimize_genie_ms: 497,
            dock_autohide_delay_ms: 200,
            dock_autohide_duration_ms: 500,
            dock_fullscreen_peek_delay_ms: 450,
            dock_attention_hop_ms: 580,
            menubar_fullscreen_exit_delay_ms: 25,
        }
    }
}

const fn default_tray_hover_open_ms() -> u32 {
    200
}

/// Tier 3: Observational shell transition tunables converged in a single typed specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellMotionTunables {
    /// Number of off/on pulses for dropdown menu selection confirmation (`1`).
    pub menu_confirm_flash_pulses: u8,
    /// Half-cycle phase duration (`off` or `on`) for each confirmation flash pulse (`45ms`).
    pub menu_confirm_pulse_ms: u32,
    /// Post-flash fadeout duration in milliseconds (`100ms`).
    pub menu_confirm_fadeout_ms: u32,
    /// Threshold separating quick click-sticky MenuBar activation from press-drag-release (`400ms`).
    pub menu_click_vs_drag_ms: u32,
    /// Long-press hold duration on a Dock icon to open its context menu (`450ms`).
    pub dock_long_press_ms: u32,
    /// Control Center open/close transition duration in milliseconds (`140ms`).
    pub control_center_transition_ms: u32,
    /// Notification banner / popover slide duration in milliseconds (`220ms`).
    pub notification_slide_ms: u32,
    /// Tahoe mini Volume HUD hold duration before fadeout (`1200ms`).
    pub volume_hud_hold_ms: u32,
    /// Tahoe mini Volume HUD fadeout duration (`250ms`).
    pub volume_hud_fade_ms: u32,
    /// Pure-opacity crossfade duration when `Reduce Motion` is active (strictly `<= 80ms`, default `75ms`).
    pub reduce_motion_fade_ms: u32,
    /// Hover dwell in milliseconds before posting V4 `NIN_POPUPOPEN` (`0x0406`) to a MenuBar system
    /// tray icon (`200ms`).
    #[serde(default = "default_tray_hover_open_ms")]
    pub tray_hover_open_ms: u32,
    /// Grace window in milliseconds (`>= SPI_GETMOUSEHOVERTIME` `400ms`) allowing third-party custom
    /// hover flyouts to materialize before showing the shell's generic text tooltip (`450ms`).
    pub tray_custom_hover_grace_ms: u32,
    /// Seam-crossing grace duration in milliseconds when moving from a MenuBar tray icon into its
    /// custom hover flyout (`85ms`).
    pub tray_hover_seam_grace_ms: u32,
    /// Hover dwell duration in milliseconds over a multi-window Dock icon before opening the
    /// Window Fan preview flyout (`400ms` default).
    pub dock_window_fan_dwell_ms: u32,
    /// Smart Dodge vs Always Overlay policy on maximized/bottom-snapped Win11 windows.
    pub dock_maximized_policy: MaximizedDockPolicy,
    /// Exposed bottom-edge dwell duration in milliseconds before migrating the singleton Dock
    /// across monitors (`200ms` default).
    pub dock_monitor_summon_dwell_ms: u32,
    /// Relative `WM_INPUT` downward over-push distance in DIPs triggering instant cross-monitor
    /// summon (`20.0 DIP` default).
    pub dock_monitor_overpush_dip: f32,
    /// Relative `WM_INPUT` downward over-push distance in DIPs triggering fullscreen Dock peek
    /// (`26.0 DIP` default).
    pub dock_fullscreen_overpush_dip: f32,
    /// Relative `WM_INPUT` downward over-push distance in DIPs waking auto-hidden/dodged Dock
    /// (`4.0 DIP` default).
    pub dock_autohide_overpush_dip: f32,
    /// Immediate touch wake dwell alongside `dock_autohide_overpush_dip` (`65ms` default).
    pub dock_autohide_touch_ms: u32,
    /// Static edge dwell fallback when waking auto-hidden/dodged Dock without `WM_INPUT` (`80ms`).
    pub dock_autohide_static_dwell_ms: u32,
    /// Hold grace duration in milliseconds after Dock submenu / Launcher / Tray flyout closes
    /// before retracting Dock (`180ms` default).
    pub dock_sub_overlay_hold_grace_ms: u32,
    /// Legacy physical-pixel downward push threshold retained for JSON config compatibility (`28px`).
    pub dock_monitor_push_threshold_px: u32,
    /// Legacy accelerated monitor summon dwell retained for JSON config compatibility (`90ms`).
    pub dock_monitor_push_dwell_ms: u32,
    /// Retract slide-down duration off the old monitor during singleton Dock migration (`95ms` default).
    pub dock_monitor_retract_ms: u32,
    /// Present slide-up spring duration on the target monitor during singleton Dock migration (`210ms` default).
    pub dock_monitor_present_ms: u32,
    /// Critically damped (`zeta = 1.00`) Dock fisheye enter envelope spring response in ms (`130ms`).
    pub dock_fisheye_enter_response_ms: u32,
    /// Critically damped (`zeta = 1.00`) Dock fisheye exit envelope spring response in ms (`150ms`).
    pub dock_fisheye_exit_response_ms: u32,
}

impl Default for ShellMotionTunables {
    fn default() -> Self {
        Self {
            menu_confirm_flash_pulses: 1,
            menu_confirm_pulse_ms: 45,
            menu_confirm_fadeout_ms: 100,
            menu_click_vs_drag_ms: 400,
            dock_long_press_ms: 450,
            control_center_transition_ms: 140,
            notification_slide_ms: 220,
            volume_hud_hold_ms: 1200,
            volume_hud_fade_ms: 250,
            reduce_motion_fade_ms: 75,
            tray_hover_open_ms: default_tray_hover_open_ms(),
            tray_custom_hover_grace_ms: 450,
            tray_hover_seam_grace_ms: 85,
            dock_window_fan_dwell_ms: 400,
            dock_maximized_policy: MaximizedDockPolicy::SmartDodge,
            dock_monitor_summon_dwell_ms: 200,
            dock_monitor_overpush_dip: 20.0,
            dock_fullscreen_overpush_dip: 26.0,
            dock_autohide_overpush_dip: 4.0,
            dock_autohide_touch_ms: 65,
            dock_autohide_static_dwell_ms: 80,
            dock_sub_overlay_hold_grace_ms: 180,
            dock_monitor_push_threshold_px: 28,
            dock_monitor_push_dwell_ms: 90,
            dock_monitor_retract_ms: 95,
            dock_monitor_present_ms: 210,
            dock_fisheye_enter_response_ms: 130,
            dock_fisheye_exit_response_ms: 150,
        }
    }
}

/// Complete 3-tier motion configuration supporting JSON hot-reload and `Reduce Motion` override.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MotionConfig {
    pub official: OfficialConstants,
    pub measured: MeasuredDefaults,
    pub tunables: ShellMotionTunables,
    /// Optional explicit user/config override (`Some(true)` forces Reduce Motion on,
    /// `Some(false)` forces it off, `None` tracks OS `SPI_GETCLIENTAREAANIMATION`).
    pub reduce_motion_override: Option<bool>,
    /// Optional per-component Optical & Physics Lab overrides persisted alongside existing motion
    /// tiers (backwards-compatible: older JSON files omitting this key default to empty).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub optical_presets: BTreeMap<String, ComponentTuningSpec>,
}

impl MotionConfig {
    /// Returns the canonical hot-reload config path `%APPDATA%\rune-mac-shell\motion_config.json`.
    pub fn default_config_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .map(|base| {
                PathBuf::from(base)
                    .join("rune-mac-shell")
                    .join("motion_config.json")
            })
    }

    /// Loads `MotionConfig` from `path`, falling back cleanly to `Default` if missing/corrupt.
    pub fn load_from_disk_or_default(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| Self::load_from_json_str(&s).ok())
            .unwrap_or_default()
    }

    /// Persists `self` to `path` as pretty-printed JSON, creating parent directories if needed.
    pub fn save_to_disk(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create config dir: {e}"))?;
        }
        let json = self
            .to_json_string_pretty()
            .map_err(|e| format!("failed to serialize motion_config.json: {e}"))?;
        std::fs::write(path, json)
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))
    }

    /// Updates a single component optical/physics preset in `path` while preserving all existing
    /// Tier 1/2/3 fields in `motion_config.json`.
    pub fn upsert_optical_preset_to_disk(
        path: &Path,
        spec: &ComponentTuningSpec,
    ) -> Result<Self, String> {
        let mut cfg = Self::load_from_disk_or_default(path);
        cfg.optical_presets
            .insert(spec.kind.slug().to_owned(), *spec);
        cfg.save_to_disk(path)?;
        Ok(cfg)
    }
    /// Parses a `MotionConfig` from a JSON string, merging any omitted fields from `Default`
    /// and enforcing safety bounds (such as `reduce_motion_fade_ms <= 80`).
    pub fn load_from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        let mut cfg: Self = serde_json::from_str(json)?;
        cfg.measured.dock_fullscreen_peek_delay_ms =
            cfg.measured.dock_fullscreen_peek_delay_ms.clamp(80, 2000);
        cfg.measured.dock_attention_hop_ms = cfg.measured.dock_attention_hop_ms.clamp(250, 1000);
        cfg.measured.menubar_fullscreen_exit_delay_ms =
            cfg.measured.menubar_fullscreen_exit_delay_ms.clamp(0, 250);
        cfg.tunables.reduce_motion_fade_ms = cfg.tunables.reduce_motion_fade_ms.min(80);
        cfg.tunables.dock_monitor_summon_dwell_ms =
            cfg.tunables.dock_monitor_summon_dwell_ms.clamp(60, 1500);
        cfg.tunables.dock_monitor_overpush_dip = if cfg.tunables.dock_monitor_overpush_dip.is_finite()
        {
            cfg.tunables.dock_monitor_overpush_dip.clamp(8.0, 60.0)
        } else {
            20.0
        };
        cfg.tunables.dock_fullscreen_overpush_dip =
            if cfg.tunables.dock_fullscreen_overpush_dip.is_finite() {
                cfg.tunables.dock_fullscreen_overpush_dip.clamp(10.0, 80.0)
            } else {
                26.0
            };
        cfg.tunables.dock_autohide_overpush_dip =
            if cfg.tunables.dock_autohide_overpush_dip.is_finite() {
                cfg.tunables.dock_autohide_overpush_dip.clamp(1.0, 20.0)
            } else {
                4.0
            };
        cfg.tunables.dock_autohide_touch_ms = cfg.tunables.dock_autohide_touch_ms.clamp(20, 250);
        cfg.tunables.dock_autohide_static_dwell_ms =
            cfg.tunables.dock_autohide_static_dwell_ms.clamp(20, 400);
        cfg.tunables.dock_sub_overlay_hold_grace_ms =
            cfg.tunables.dock_sub_overlay_hold_grace_ms.clamp(0, 500);
        cfg.tunables.dock_monitor_push_threshold_px =
            cfg.tunables.dock_monitor_push_threshold_px.clamp(8, 200);
        cfg.tunables.dock_monitor_push_dwell_ms =
            cfg.tunables.dock_monitor_push_dwell_ms.clamp(30, 600);
        cfg.tunables.dock_monitor_retract_ms =
            cfg.tunables.dock_monitor_retract_ms.clamp(40, 400);
        cfg.tunables.dock_monitor_present_ms =
            cfg.tunables.dock_monitor_present_ms.clamp(60, 500);
        cfg.tunables.dock_fisheye_enter_response_ms =
            cfg.tunables.dock_fisheye_enter_response_ms.clamp(50, 400);
        cfg.tunables.dock_fisheye_exit_response_ms =
            cfg.tunables.dock_fisheye_exit_response_ms.clamp(50, 400);
        Ok(cfg)
    }

    /// Serializes this `MotionConfig` to pretty-printed JSON.
    pub fn to_json_string_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Resolves effective `Reduce Motion` given the OS preference (`true` when OS animations are disabled).
    #[inline]
    pub const fn resolve_effective_reduce_motion(&self, os_reduce_motion: bool) -> bool {
        match self.reduce_motion_override {
            Some(v) => v,
            None => os_reduce_motion,
        }
    }

    /// Returns the clamped pure-opacity fade duration (`<= 80ms`) used under `Reduce Motion`.
    #[inline]
    pub const fn effective_reduce_motion_fade_ms(&self) -> u32 {
        if self.tunables.reduce_motion_fade_ms > 80 {
            80
        } else {
            self.tunables.reduce_motion_fade_ms
        }
    }

    /// Returns the user-configurable Dock auto-hide delay in seconds (`>= 0.0`).
    #[inline]
    pub fn dock_autohide_delay_secs(&self) -> f64 {
        f64::from(self.measured.dock_autohide_delay_ms) / 1000.0
    }

    /// Returns the user-configurable Dock Window Fan hover dwell delay in seconds (`>= 0.0`).
    #[inline]
    pub fn dock_window_fan_dwell_secs(&self) -> f64 {
        f64::from(self.tunables.dock_window_fan_dwell_ms) / 1000.0
    }

    /// Returns the strictly critically damped (`zeta = 1.00`) Dock fisheye enter envelope spring.
    #[inline]
    pub fn dock_fisheye_enter_spring(&self) -> rune::Spring {
        let secs = (f32::from(self.tunables.dock_fisheye_enter_response_ms as u16) / 1000.0)
            .clamp(0.05, 0.40);
        rune::Spring::new(secs, 0.0)
    }

    /// Returns the strictly critically damped (`zeta = 1.00`) Dock fisheye exit envelope spring.
    #[inline]
    pub fn dock_fisheye_exit_spring(&self) -> rune::Spring {
        let secs = (f32::from(self.tunables.dock_fisheye_exit_response_ms as u16) / 1000.0)
            .clamp(0.05, 0.40);
        rune::Spring::new(secs, 0.0)
    }
}

/// Computes dynamic window resize transition duration in milliseconds from `max_delta_dip`
/// using Tier 1 AppKit scaling (`(abs(delta) / 150.0) * sec_per_150px * 1000.0`) clamped to
/// `[window_resize_min_ms, window_resize_max_ms]`, or `0` when `cfg.resolve_effective_reduce_motion(false)` is true.
pub fn compute_window_resize_duration_ms(max_delta_dip: f32, cfg: &MotionConfig) -> u32 {
    compute_window_resize_duration_ms_with_motion(max_delta_dip, cfg, false)
}

/// Computes dynamic window resize transition duration in milliseconds, honoring `os_reduce_motion`
/// merged with `cfg.reduce_motion_override` (returns `0` when Reduce Motion is active).
pub fn compute_window_resize_duration_ms_with_motion(
    max_delta_dip: f32,
    cfg: &MotionConfig,
    os_reduce_motion: bool,
) -> u32 {
    if cfg.resolve_effective_reduce_motion(os_reduce_motion) {
        return 0;
    }
    let min_ms = cfg.official.window_resize_min_ms;
    let max_ms = cfg.official.window_resize_max_ms.max(min_ms);
    if !max_delta_dip.is_finite() || !cfg.official.window_resize_sec_per_150px.is_finite() {
        return min_ms;
    }
    let raw_ms = (max_delta_dip.abs() / 150.0)
        * (cfg.official.window_resize_sec_per_150px.max(0.0) * 1000.0);
    (raw_ms.round() as u32).clamp(min_ms, max_ms)
}

/// Returns `true` if an informational Dock attention bounce should fire (`false` when the app is
/// already the active foreground application).
#[inline]
pub const fn should_trigger_informational_bounce(is_foreground_app: bool) -> bool {
    !is_foreground_app
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_json_hot_reload_merge_cleanly() {
        let def = MotionConfig::default();
        assert_eq!(def.official.dock_bounce_informational_ms, 1000);
        assert_eq!(
            def.official.dock_bounce_critical,
            BouncePolicy::ContinuousUntilActivated
        );
        assert!((def.official.window_resize_sec_per_150px - 0.20).abs() < 1e-6);
        assert_eq!(def.measured.minimize_genie_ms, 495);
        assert_eq!(def.measured.unminimize_genie_ms, 497);
        assert_eq!(def.measured.dock_autohide_delay_ms, 200);
        assert_eq!(def.measured.dock_autohide_duration_ms, 500);
        assert_eq!(def.tunables.menu_confirm_flash_pulses, 1);
        assert_eq!(def.tunables.menu_confirm_pulse_ms, 45);
        assert_eq!(def.tunables.menu_click_vs_drag_ms, 400);
        assert_eq!(def.tunables.dock_long_press_ms, 450);
        assert_eq!(def.tunables.control_center_transition_ms, 140);
        assert_eq!(def.tunables.notification_slide_ms, 220);
        assert_eq!(def.tunables.volume_hud_hold_ms, 1200);
        assert_eq!(def.tunables.volume_hud_fade_ms, 250);
        assert!(def.tunables.reduce_motion_fade_ms <= 80);
        assert_eq!(def.tunables.tray_hover_open_ms, 200);

        let partial = r#"{
            "measured": { "dock_autohide_delay_ms": 0 },
            "tunables": { "reduce_motion_fade_ms": 150 },
            "reduce_motion_override": true
        }"#;
        let loaded = MotionConfig::load_from_json_str(partial).expect("valid partial json");
        assert_eq!(loaded.measured.dock_autohide_delay_ms, 0);
        assert_eq!(loaded.measured.minimize_genie_ms, 495);
        assert_eq!(loaded.tunables.reduce_motion_fade_ms, 80);
        assert_eq!(loaded.tunables.tray_hover_open_ms, 200);
        assert!(loaded.resolve_effective_reduce_motion(false));

        // Explicit JSON override for `tray_hover_open_ms` must be honored while omitted key defaults to 200.
        let custom_tray = MotionConfig::load_from_json_str(
            r#"{ "tunables": { "tray_hover_open_ms": 180 } }"#,
        )
        .expect("custom tray hover json");
        assert_eq!(custom_tray.tunables.tray_hover_open_ms, 180);
    }

    #[test]
    fn window_resize_duration_clamps_and_honors_reduce_motion() {
        let mut cfg = MotionConfig::default();
        assert_eq!(compute_window_resize_duration_ms(10.0, &cfg), 120);
        assert_eq!(compute_window_resize_duration_ms(150.0, &cfg), 200);
        assert_eq!(compute_window_resize_duration_ms(900.0, &cfg), 450);
        assert_eq!(
            compute_window_resize_duration_ms_with_motion(150.0, &cfg, true),
            0
        );

        cfg.reduce_motion_override = Some(true);
        assert_eq!(compute_window_resize_duration_ms(150.0, &cfg), 0);

        cfg.reduce_motion_override = Some(false);
        assert_eq!(
            compute_window_resize_duration_ms_with_motion(150.0, &cfg, true),
            200
        );
    }

    #[test]
    fn informational_bounce_skips_foreground_app() {
        assert!(!should_trigger_informational_bounce(true));
        assert!(should_trigger_informational_bounce(false));
    }

    #[test]
    fn window_fan_dwell_defaults_backcompat_json_override_and_reduce_motion() {
        let def = MotionConfig::default();
        assert_eq!(def.tunables.dock_window_fan_dwell_ms, 400);
        assert!((def.dock_window_fan_dwell_secs() - 0.4).abs() < 1e-9);

        // Legacy motion_config.json omitting `dock_window_fan_dwell_ms` must keep 400ms default.
        let legacy_json = r#"{
            "tunables": {
                "dock_long_press_ms": 500
            }
        }"#;
        let legacy = MotionConfig::load_from_json_str(legacy_json).expect("legacy json");
        assert_eq!(legacy.tunables.dock_long_press_ms, 500);
        assert_eq!(legacy.tunables.dock_window_fan_dwell_ms, 400);

        // Explicit JSON override and Reduce Motion pure-opacity fade cap (`<= 80ms`).
        let custom_json = r#"{
            "tunables": {
                "dock_window_fan_dwell_ms": 250,
                "reduce_motion_fade_ms": 120
            },
            "reduce_motion_override": true
        }"#;
        let custom = MotionConfig::load_from_json_str(custom_json).expect("custom json");
        assert_eq!(custom.tunables.dock_window_fan_dwell_ms, 250);
        assert!((custom.dock_window_fan_dwell_secs() - 0.25).abs() < 1e-9);
        assert_eq!(custom.effective_reduce_motion_fade_ms(), 80);
        assert!(custom.resolve_effective_reduce_motion(false));
    }

    #[test]
    fn win11_dock_policy_and_dual_channel_tunables_deserialize_and_clamp() {
        let def = MotionConfig::default();
        assert_eq!(def.tunables.dock_maximized_policy, MaximizedDockPolicy::SmartDodge);
        assert_eq!(def.measured.dock_fullscreen_peek_delay_ms, 450);
        assert_eq!(def.measured.dock_attention_hop_ms, 580);
        assert_eq!(def.measured.menubar_fullscreen_exit_delay_ms, 25);
        assert_eq!(def.tunables.dock_monitor_summon_dwell_ms, 200);
        assert_eq!(def.tunables.dock_monitor_retract_ms, 95);
        assert_eq!(def.tunables.dock_monitor_present_ms, 210);
        assert!((def.tunables.dock_monitor_overpush_dip - 20.0).abs() < 1e-6);
        assert!((def.tunables.dock_fullscreen_overpush_dip - 26.0).abs() < 1e-6);
        assert!((def.tunables.dock_autohide_overpush_dip - 4.0).abs() < 1e-6);
        assert_eq!(def.tunables.dock_autohide_touch_ms, 65);
        assert_eq!(def.tunables.dock_autohide_static_dwell_ms, 80);
        assert_eq!(def.tunables.dock_sub_overlay_hold_grace_ms, 180);

        let custom = MotionConfig::load_from_json_str(
            r#"{
                "measured": {
                    "dock_fullscreen_peek_delay_ms": 600,
                    "dock_attention_hop_ms": 580,
                    "menubar_fullscreen_exit_delay_ms": 25
                },
                "tunables": {
                    "dock_maximized_policy": "always_overlay",
                    "dock_monitor_overpush_dip": 999.0,
                    "dock_fullscreen_overpush_dip": 2.0,
                    "dock_autohide_overpush_dip": 5.5
                }
            }"#,
        )
        .expect("policy json");
        assert_eq!(
            custom.tunables.dock_maximized_policy,
            MaximizedDockPolicy::AlwaysOverlay
        );
        assert_eq!(custom.measured.dock_fullscreen_peek_delay_ms, 600);
        assert!((custom.tunables.dock_monitor_overpush_dip - 60.0).abs() < 1e-5);
        assert!((custom.tunables.dock_fullscreen_overpush_dip - 10.0).abs() < 1e-5);
        assert!((custom.tunables.dock_autohide_overpush_dip - 5.5).abs() < 1e-5);
    }
}
