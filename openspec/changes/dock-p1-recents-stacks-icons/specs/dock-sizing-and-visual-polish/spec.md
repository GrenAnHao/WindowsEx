# Spec Delta: Dock Sizing Configuration and Visual Polish

## Purpose

Exposes live-configurable Dock resting icon size and magnification scale while adding contrast-adaptive running indicator dots and debounced attention bounce with auto-hide peek.

## ADDED Requirements

### Requirement: Live-Configurable Dock Resting Icon Size and Magnification Scale
Users MUST be able to configure Dock resting icon size (`32.0..=72.0 DIP`, default `44.0 DIP`) and maximum hover magnification (`1.0..=2.0`, default `1.48`), with changes persisted and applied immediately without restarting.

#### Scenario: Changing Dock icon size recalculates concentric geometry and layout live
- **WHEN** the user updates the configured Dock resting icon size within `32.0..=72.0 DIP`
- **THEN** the shell SHALL persist the new value, recompute effective resting size (still bounded by auto-shrink), preserve `|R_outer - (R_inner + Padding)| <= 1.0 DIP`, resize the centered Dock window and DirectComposition glass clip, and update `usable_desktop_rect()` immediately

#### Scenario: Setting magnification to 1.0 disables hover fisheye cleanly
- **WHEN** the user sets the Dock magnification factor to `1.0`
- **THEN** hovering across the Dock SHALL keep all icons at `1.0x` scale with zero horizontal capsule expansion while preserving hover tooltips and click interactions

### Requirement: Contrast-Adaptive Running Indicator Dots on a Flat Baseline
Running indicator dots MUST adapt between light and dark fills based on background luminance under the Dock with hysteresis while remaining locked to a flat bottom baseline.

#### Scenario: Light desktop wallpaper switches running dots to high-contrast dark fill
- **WHEN** the desktop wallpaper strip beneath the Dock exceeds the bright luminance threshold (`> 0.53`)
- **THEN** the Dock SHALL render `4x4 DIP` circular running dots in high-contrast dark fill, and SHALL switch back to light fill only when luminance falls to or below `0.45` (preventing flicker near the threshold)

#### Scenario: Running dots remain vertically anchored during magnification and bounce
- **WHEN** an icon magnifies under pointer hover or bounces during launch or attention alerts
- **THEN** its `4x4 DIP` running indicator dot SHALL remain locked to the flat bottom Dock baseline (`<= 1px` vertical centroid drift)

### Requirement: Debounced Attention Bounce with Auto-Hide Peek
Incoming application attention alerts (`HSHELL_FLASH`) MUST trigger a non-intrusive attention bounce with debounce and temporary auto-hide peek while ignoring non-flash redraw noise.

#### Scenario: Background app flash triggers debounced attention bounce and auto-hide peek
- **WHEN** a non-foreground application emits `HSHELL_FLASH` (`0x8006`) and `Reduce Motion` is disabled
- **THEN** the Dock SHALL trigger an attention bounce on that app's slot (debounced for `5.0 s` against repeated flash pulses), temporarily peek the Dock if auto-hidden, and stop bouncing cleanly at the end of the current hop when the app is focused or after 5 hops

#### Scenario: Regular title redraws never trigger attention bounce
- **WHEN** a window updates its title or emits `HSHELL_REDRAW` without the flash bit (`0x8006`)
- **THEN** the Dock MUST NOT start an attention bounce or peek an auto-hidden Dock
