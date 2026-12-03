# Motion Config Specification

## ADDED Requirements

### Requirement: Three-Tier Motion Configuration Schema
The system SHALL organize shell motion timings into three explicit tiers (`OfficialConstants`, `MeasuredDefaults`, and `ShellMotionTunables`) and SHALL load overrides from JSON without restarting the shell.

#### Scenario: Tier 1 official constants and foreground-safe informational bounce
- **WHEN** an application requests informational attention while already in the foreground
- **THEN** the informational bounce (`dock_bounce_informational_ms = 1000`) MUST NOT trigger, and when in the background it bounces for `1000 ms` while critical attention uses `ContinuousUntilActivated`

#### Scenario: Dynamic window resize duration scaling
- **WHEN** a menu Fill, Tile, or Center resize moves edges by `max_delta_dip`
- **THEN** the duration MUST equal `(abs(max_delta_dip) / 150.0) * (window_resize_sec_per_150px * 1000.0)` using `0.20s` per `150px` clamped to `[window_resize_min_ms, window_resize_max_ms]`, or `0 ms` when Reduce Motion is active

#### Scenario: Tier 2 measured defaults and Tier 3 tunables JSON hot-reload
- **WHEN** a valid motion JSON payload overrides `MeasuredDefaults` (`minimize_genie_ms = 495`, `unminimize_genie_ms = 497`, `dock_autohide_delay_ms = 200`, `dock_autohide_duration_ms = 500`) or `ShellMotionTunables` (`menu_confirm_flash_pulses = 2`, `menu_click_vs_drag_ms = 400`, `dock_long_press_ms = 450`, `control_center_transition_ms = 140`, `notification_slide_ms = 220`, `volume_hud_hold_ms = 1200`, `volume_hud_fade_ms = 250`, `reduce_motion_fade_ms = 75`)
- **THEN** the active configuration MUST update immediately with the new bounds, including `dock_autohide_delay_ms = 0`

### Requirement: First-Class Reduce Motion Resolution and Enforcement
The system SHALL resolve effective `reduce_motion` from the OS `SPI_GETCLIENTAREAANIMATION` state and optional Control Center user override, updating live on `WM_SETTINGCHANGE` and suppressing spatial motion.

#### Scenario: OS Reduce Motion detected via SystemParametersInfoW and WM_SETTINGCHANGE
- **WHEN** `SPI_GETCLIENTAREAANIMATION` reports client area animations disabled (`false`) or `WM_SETTINGCHANGE` notifies a change and no user override is set
- **THEN** effective `reduce_motion` MUST resolve to `true` and update immediately in runtime state

#### Scenario: Control Center Reduce Motion toggle overrides OS state
- **WHEN** the user toggles the `Reduce Motion` card inside Control Center
- **THEN** the explicit override SHALL take precedence over the OS setting and persist in shell state

#### Scenario: Spatial motion and Dock fisheye disabled under Reduce Motion
- **WHEN** effective `reduce_motion` is `true`
- **THEN** transitions MUST execute instantaneously or via pure opacity cross-fade in `<= 80 ms` (`reduce_motion_fade_ms = 75`), Dock cosine-bell fisheye magnification MUST remain locked at `1.0x`, vertical icon lift and bounce MUST be suppressed, and running dots MUST stay on the straight bottom baseline
