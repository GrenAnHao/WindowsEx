# Spec Delta: Dock Downloads Folder Stack

## Purpose

Provides a configurable macOS-style Downloads folder stack on the trailing side of the Dock immediately left of the Recycle Bin, letting users browse and open recent downloads in a frosted-glass popover without opening File Explorer first.

## ADDED Requirements

### Requirement: Configurable Downloads Stack Slot Placement
When enabled, the Downloads folder stack SHALL appear inside the trailing utility zone immediately to the left of the Recycle Bin after the trailing vertical divider.

#### Scenario: Downloads Stack renders between the trailing divider and Recycle Bin
- **WHEN** the Downloads Stack setting is enabled
- **THEN** the Dock SHALL render the Downloads folder slot directly left of the Recycle Bin, using the Windows Known Folder `Downloads` path by default or a user-configured custom folder path when set

#### Scenario: Removing or disabling Downloads Stack collapses the slot immediately
- **WHEN** the user selects "Remove from Dock" from the Downloads Stack context menu or disables the setting
- **THEN** the shell SHALL persist the disabled state and remove the Downloads Stack slot immediately without disturbing pinned apps or the Recycle Bin

### Requirement: Recent Downloads Frosted-Glass Popover Listing
Clicking the Downloads Stack MUST open a non-activating frosted-glass popover displaying up to 15 most recent non-hidden items in reverse chronological order plus an Explorer action.

#### Scenario: Clicking Downloads Stack lists up to 15 recent visible entries
- **WHEN** the user left-clicks the Downloads Stack icon
- **THEN** the shell SHALL enumerate the configured folder, exclude `.`-prefixed hidden entries and `desktop.ini`, sort entries newest-first by creation/modification time, display up to 15 truncated item rows with a trailing "Open in Explorer" row inside the shared non-activating glass popover, and open any clicked file or folder with the OS default handler

#### Scenario: Empty Downloads folder shows a disabled empty-state row
- **WHEN** the user clicks the Downloads Stack while the folder contains zero visible items
- **THEN** the popover SHALL render a dimmed disabled empty-state row above "Open in Explorer" rather than failing or closing silently

### Requirement: Downloads Stack Context Menu and Safe Drop Rejection
The Downloads Stack SHALL expose a localized context menu and MUST reject external file drops to prevent accidental file moves.

#### Scenario: Right-clicking Downloads Stack opens its dedicated context menu
- **WHEN** the user right-clicks the Downloads Stack icon
- **THEN** the shell SHALL open a context menu anchored above the icon offering "Open Downloads" and "Remove from Dock"

#### Scenario: Dragging files over the Downloads Stack shows drop-denied cursor
- **WHEN** the user drags external files over the Downloads Stack icon
- **THEN** OLE hit-testing SHALL return `DROPEFFECT_NONE` and dropping files over that slot MUST perform no filesystem operation
