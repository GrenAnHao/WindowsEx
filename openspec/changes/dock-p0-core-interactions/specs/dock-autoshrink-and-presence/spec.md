# Spec Delta: Dock Auto-Shrink and Slot Presence Transitions

## Purpose

Ensures the floating Dock never overflows or clips off the monitor edges as application count grows by dynamically scaling resting icon geometry, while animating newly appearing and departing Dock slots smoothly with full Reduce Motion compliance.

## ADDED Requirements

### Requirement: Screen-Width Overflow Auto-Shrink
When the total resting width of all Dock slots, dividers, and padding would exceed the available monitor width minus `16.0 DIP` margins on each side, the Dock MUST proportionally shrink its effective resting icon size so the entire capsule remains within screen bounds.

#### Scenario: Many open applications shrink resting icons instead of clipping off-screen
- **WHEN** the combined width of Dock items, divider, and capsule padding exceeds `monitor_width_dip - 32.0 DIP`
- **THEN** the Dock SHALL compute an effective resting icon size strictly below the configured baseline (clamped to a minimum of `24.0 DIP`), scale inter-icon spacing proportionally, and keep the entire capsule plus `>= 20.0 DIP` outer shadow margin inside the display bounds

#### Scenario: Closing applications restores the configured resting icon size
- **WHEN** enough unpinned applications close that all remaining Dock slots fit within `monitor_width_dip - 32.0 DIP` at the configured resting icon size
- **THEN** the effective resting icon size SHALL return to the configured baseline without requiring a restart

#### Scenario: Concentric corner law and flat dot baseline hold under auto-shrink
- **WHEN** auto-shrink reduces the effective resting icon size below `44.0 DIP`
- **THEN** outer pill corner radius, inner icon corner radius, and top/side padding SHALL preserve `|R_outer - (R_inner + Padding)| <= 1.0 DIP` and all running indicator dots SHALL remain aligned on a straight bottom baseline

### Requirement: Smooth Slot Presence Entrance and Exit Transitions
Newly appearing unpinned Dock icons and departing closed or unpinned icons SHALL animate their horizontal slot width and opacity smoothly rather than popping instantaneously, while collapsing to zero idle frames once settled.

#### Scenario: Newly launched unpinned application expands smoothly into the Dock
- **WHEN** an unpinned application opens its first eligible window
- **THEN** its Dock slot SHALL animate presence from `0.0` to `1.0` so the capsule widens smoothly without displacing pinned slot indices

#### Scenario: Closing an unpinned application collapses its slot before removal
- **WHEN** the last window of an unpinned application closes or a non-running pinned icon is unpinned
- **THEN** the departing slot SHALL remain at its index while animating presence from `1.0` to `0.0`, ignore click and drop hit-testing while departing, and be pruned once presence falls below `0.02`

#### Scenario: Settled presence animations return to zero idle rendering
- **WHEN** all active entrance and exit presence transitions finish converging
- **THEN** the Dock animation loop SHALL settle cleanly and emit zero idle Present frames

#### Scenario: Reduce Motion collapses presence transitions to instant snap
- **WHEN** `Reduce Motion` is enabled and an unpinned application opens or closes
- **THEN** the slot SHALL appear or be removed immediately without intermediate width expansion or collapse animation frames
