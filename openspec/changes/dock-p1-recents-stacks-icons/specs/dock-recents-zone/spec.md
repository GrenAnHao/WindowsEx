# Spec Delta: Dock Recent Apps Zone

## Purpose

Adds a macOS-style Recent Apps zone to the floating Dock displaying up to three most recently closed unpinned applications separated by a dedicated vertical divider, allowing one-click relaunch without permanently pinning them.

## ADDED Requirements

### Requirement: Tracking Up to Three Recently Quit Unpinned Applications
When Recent Apps display is enabled, the Dock MUST track and persist up to 3 most recently quit unpinned applications in most-recent-first order.

#### Scenario: Quitting an unpinned application adds it to Recent Apps
- **WHEN** the last window of an unpinned application closes and Recent Apps is enabled
- **THEN** the shell SHALL prepend that application to the Recent Apps list, deduplicate by application identity, trim the list to at most 3 entries, and persist it atomically across restarts

#### Scenario: Pinned applications never appear in Recent Apps
- **WHEN** a pinned application quits or a recent application is pinned by the user
- **THEN** that application MUST NOT appear in the Recent Apps section and SHALL be removed from persisted Recent Apps if already present

### Requirement: Dedicated Recent Apps Divider and In-Place Launch Reuse
Recent Apps SHALL appear between Pinned applications and the trailing utility section with clear vertical divider separation, and launching a recent entry MUST reuse its slot in place.

#### Scenario: Dual vertical dividers separate Pinned, Recent/Running, and Trailing zones
- **WHEN** at least one pinned application and at least one recent or unpinned running application are present on the Dock
- **THEN** the Dock SHALL render a `1px` vertical divider between the Pinned zone and the Recent/Running zone in addition to the trailing divider before the Downloads Stack / Recycle Bin

#### Scenario: Launching a recent application reuses its existing slot without jumping
- **WHEN** the user clicks an icon in the Recent Apps section to launch it
- **THEN** the running application SHALL attach to that exact Dock slot without creating a duplicate icon or shifting pinned slot indices

### Requirement: Recent Apps Visibility Toggle and Individual Removal
Users MUST be able to toggle the Recent Apps section globally and remove individual recent items via context menu.

#### Scenario: Removing a single recent application via context menu
- **WHEN** the user right-clicks a non-running Recent Apps icon and selects "Remove from Recents"
- **THEN** the shell SHALL remove that entry from persistent Recent Apps storage and collapse its Dock slot cleanly

#### Scenario: Disabling Recent Apps hides the section immediately
- **WHEN** the user toggles "Show Recent Apps" off from the Dock context menu or settings
- **THEN** non-running recent entries SHALL be removed from the Dock immediately without restarting the shell
