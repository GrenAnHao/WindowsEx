# Dock Multi-Monitor Secondary Docks Specification

## Purpose

Defines hot-pluggable floating Dock instances on secondary displays with per-monitor DPI scaling, independent fullscreen hiding and auto-hide peek, mirrored state with single-writer persistence, and strict zero-AppBar workarea non-intrusion.

## ADDED Requirements

### Requirement: Secondary Dock lifecycle and display hot-plug reconciliation
When secondary Docks are enabled and two or more displays are connected, the shell SHALL display an independent floating DirectComposition Dock centered along the bottom edge of each non-primary display. Display connect, disconnect, geometry, and DPI change events SHALL reconcile secondary Dock windows after a `400 ms` debounce so added monitors receive a Dock, changed monitors reposition cleanly, and disconnected monitors tear down with zero orphan windows.

#### Scenario: Connecting a secondary monitor spawns a matching Dock
- **WHEN** secondary Docks are enabled and a second monitor is attached while the shell is running
- **THEN** after the `400 ms` display reconciliation debounce, a floating DirectComposition Dock appears centered at the bottom of the new monitor without restarting the shell

#### Scenario: Disconnecting a monitor or disabling secondary Docks tears down cleanly
- **WHEN** a secondary monitor is disconnected or the user disables secondary Docks in settings
- **THEN** the corresponding secondary Dock's compositor backdrop, hit-test subclass, and native window are torn down cleanly with zero leaked windows or crash

### Requirement: Per-monitor DPI scaling and zero workarea intrusion
Each secondary Dock SHALL calculate its logical-to-physical window bounds, continuous-squircle backdrop clip, hit-test regions, and pointer coordinates strictly from its host monitor's effective DPI scale and physical desktop rect. Neither primary nor secondary Docks SHALL EVER register a bottom AppBar (`ABE_BOTTOM`) or modify any display's workarea (`SPI_SETWORKAREA`).

#### Scenario: Mixed-DPI monitors render sharp concentric Docks at accurate coordinates
- **WHEN** the primary monitor runs at `150%` DPI and a secondary monitor runs at `100%` DPI
- **THEN** each Dock renders crisp concentric squircle geometry and exact pointer hit-testing matching its own monitor's DPI scale with no coordinate offset or clipping

#### Scenario: Secondary Docks never shrink any display's workarea
- **WHEN** secondary Docks are active across multiple displays and an application maximizes on a secondary display
- **THEN** the secondary display's system workarea remains unmodified and no `ABE_BOTTOM` AppBar is registered for any monitor

### Requirement: Per-monitor fullscreen isolation and independent auto-hide
A true fullscreen window on one monitor SHALL hide and release the GPU surface of only that monitor's Dock (preserving bottom-edge overlay peek on hover) while keeping Docks on all other monitors visible and interactive. Auto-hide reveal, bottom-edge peek, and hover magnification SHALL track pointer proximity independently per monitor.

#### Scenario: Fullscreen video on secondary monitor hides only that monitor's Dock
- **WHEN** a fullscreen application occupies the secondary monitor while normal desktop windows occupy the primary monitor
- **THEN** the secondary monitor's Dock hides and releases its GPU surface while the primary monitor's Dock remains visible and interactive

#### Scenario: Bottom-edge hover reveals only the hovered monitor's auto-hidden Dock
- **WHEN** Dock auto-hide is enabled across two monitors and the pointer reaches the bottom `4 DIP` edge of the secondary monitor for the auto-hide dwell delay
- **THEN** only the secondary monitor's Dock slides into view while the primary monitor's Dock remains hidden

### Requirement: Mirrored configuration, single-writer persistence, and shared GPU device
All secondary Docks SHALL render using the shell's single shared GPU device and display mirrored pinned applications, running indicators, recents, downloads stack, icon overrides, and visual settings. User actions triggered from a secondary Dock SHALL route through the single primary state coordinator so only one writer persists configuration files, and popovers opened from a secondary Dock SHALL anchor directly above that monitor's Dock.

#### Scenario: Pinning or reordering on a secondary Dock syncs across all displays
- **WHEN** the user reorders or unpins an icon on a secondary monitor's Dock
- **THEN** the change is persisted once by the primary coordinator and immediately reflected identically on the primary and all secondary Docks

#### Scenario: Opening a context menu or Window Fan on a secondary Dock anchors on that monitor
- **WHEN** the user right-clicks an icon or triggers a Window Fan on a secondary monitor's Dock
- **THEN** the frosted-glass popover opens above that icon on the secondary monitor using that monitor's DPI scale and physical bounds
