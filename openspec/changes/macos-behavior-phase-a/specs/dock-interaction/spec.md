# Dock Interaction Specification

## ADDED Requirements

### Requirement: Six-Branch Dock Left-Click Activation FSM
A plain left-click on a Dock application icon MUST evaluate the six macOS activation branches rather than minimizing foreground windows or popping up Windows-style thumbnail lists.

#### Scenario: Branch 1 — Application not running
- **WHEN** the user left-clicks a pinned Dock icon whose process is not running
- **THEN** the shell SHALL launch the application and trigger launch bounce only if launch animation is enabled, Reduce Motion is off, and the app is not already foreground

#### Scenario: Branch 2 — Running in background with at least one unminimized window
- **WHEN** the user left-clicks a background app that has one or more unminimized windows
- **THEN** the shell SHALL unhide any app-hidden windows, bring ALL unminimized windows of that app to the front preserving their relative Z-order, focus only the most recently active window as Key, and leave already-minimized (`IsIconic`) windows minimized

#### Scenario: Branch 3 — Application already foreground
- **WHEN** the user left-clicks the Dock icon of the currently foreground application with no modifiers
- **THEN** the shell SHALL execute reopen semantics as a no-op keeping windows frontmost and MUST NEVER minimize or cycle its windows

#### Scenario: Branch 4 — Running with all windows minimized
- **WHEN** the user left-clicks a running application whose windows are all `IsIconic` minimized
- **THEN** the shell SHALL restore and focus ONLY the single most recently minimized window and leave all other minimized windows in the Dock

#### Scenario: Branch 5 — Running with zero top-level windows
- **WHEN** the user left-clicks a running application that currently has zero eligible top-level windows
- **THEN** the shell SHALL invoke reopen/relaunch to open a main window for that application

#### Scenario: Branch 6 — Active window resides on another workspace or hidden state
- **WHEN** the user left-clicks a running application whose active windows are hidden by `Alt+Click` or assigned across desktops
- **THEN** the shell SHALL unhide its tracked windows and restore foreground focus without disrupting minimized windows

### Requirement: Dock Modifier Matrix, Long-Press, and Drop-to-Open
The Dock SHALL dispatch macOS-aligned modifier clicks, `450 ms` long-press context menus, and `WM_DROPFILES` file drops onto application icons.

#### Scenario: Alt+Click foreground app hides app and switches to previous app
- **WHEN** the user holds `Alt` (Option) and left-clicks the currently foreground Dock icon
- **THEN** the shell SHALL hide all visible windows of that foreground app, record them in the fail-safe restore registry, and focus the previously active application

#### Scenario: Alt+Ctrl or Alt+Win Click isolates target application
- **WHEN** the user holds `Alt` plus `Ctrl` or `Win` (`Option+Command`) and left-clicks any Dock app icon
- **THEN** the shell SHALL activate/restore or launch the target application and hide all other normal applications' windows

#### Scenario: Ctrl or Win Click reveals item in Explorer
- **WHEN** the user holds `Ctrl` or `Win` (without `Alt`) and left-clicks a Dock icon
- **THEN** the shell SHALL reveal the executable or shortcut target in File Explorer using `SHOpenFolderAndSelectItems`

#### Scenario: 450ms long-press opens Dock context menu
- **WHEN** the user presses and holds the primary mouse button on a Dock icon for `>= 450 ms` without dragging
- **THEN** the shell SHALL open the Dock context menu for that application

#### Scenario: Dropping files onto a Dock app icon opens them
- **WHEN** external files are dropped via `WM_DROPFILES` over a Dock application icon
- **THEN** the shell SHALL launch or invoke that application with the dropped file paths as arguments

### Requirement: External Direct Window Click Isolation
Clicking directly on an application window outside the Dock SHALL only raise and focus that single clicked window.

#### Scenario: Clicking a background application window outside the Dock
- **WHEN** the user clicks directly on one window of a multi-window background application
- **THEN** only the clicked window SHALL become foreground Key and sibling windows of the same application MUST NOT be raised as a group
