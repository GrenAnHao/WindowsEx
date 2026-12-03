# Window Geometry Specification

## ADDED Requirements

### Requirement: Dynamic Non-Cached Usable Desktop Rect for Menu Commands
The shell SHALL compute a fresh, non-cached `usable_desktop_rect()` per monitor exclusively for MenuBar Window Fill, Tile (Left/Right Half), and Center actions.

#### Scenario: Usable desktop rect when resting Dock is visible
- **WHEN** `dock_auto_hide` is `false`
- **THEN** `usable_desktop_rect()` MUST deduct the top MenuBar height from `monitor.top` and MUST deduct the resting Dock height plus bottom margin from `monitor.bottom`

#### Scenario: Usable desktop rect when Dock auto-hide is enabled
- **WHEN** `dock_auto_hide` is `true`
- **THEN** `usable_desktop_rect()` MUST deduct the top MenuBar height from `monitor.top` and MUST extend its bottom edge to `monitor.bottom`

### Requirement: Unobstructed Manual Window Drag Under Topmost Dock
System `SPI_SETWORKAREA` SHALL reserve only the top MenuBar strip so manually dragged or resized windows can enter the bottom Dock zone without being pushed away while remaining underneath the Dock.

#### Scenario: System workarea excludes Dock height
- **WHEN** `ExplorerGuard` configures the primary monitor workarea via `SPI_SETWORKAREA`
- **THEN** the workarea MUST remain `(mon.left, mon.top + menubar_h, mon.right, mon.bottom)` regardless of whether the Dock is resting or auto-hidden

#### Scenario: Window manually dragged into bottom Dock zone
- **WHEN** a user manually drags or resizes a normal floating window into the bottom Dock region
- **THEN** the shell MUST NOT push or constrain the window out of the Dock region, MUST NOT trigger auto-hide dodging for a non-fullscreen floating drag, and the Dock SHALL remain `HWND_TOPMOST` rendering over the overlapped window region

### Requirement: Fullscreen Chrome Suppression and Overlay Edge Peek
Entering true fullscreen SHALL hide the MenuBar and Dock without altering the fullscreen window bounds and SHALL reveal them strictly as overlays on edge dwell.

#### Scenario: True fullscreen window covers entire monitor
- **WHEN** a foreground window covers the entire monitor bounds
- **THEN** the MenuBar and Dock SHALL hide cleanly without resizing or pushing the fullscreen window

#### Scenario: Edge peek over true fullscreen window
- **WHEN** the cursor enters the top `2 DIP` strip or dwells in the bottom `4 DIP` strip for `dock_autohide_delay_ms`
- **THEN** the MenuBar or Dock SHALL reveal as an `HWND_TOPMOST` overlay over the fullscreen content without resizing the fullscreen window, and hide again after leaving the active surface
