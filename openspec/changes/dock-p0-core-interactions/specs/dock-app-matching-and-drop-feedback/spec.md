# Spec Delta: Dock App Matching and Drop-to-Launch Feedback

## Purpose

Improves reliability of grouping running Windows applications onto pinned Dock slots—especially multi-profile Chromium browsers and Squirrel-launched apps—and ensures file drops onto non-running Dock apps produce consistent macOS launch bounce feedback.

## ADDED Requirements

### Requirement: Four-Tier Anti-Ambiguity Window-to-Pinned Slot Matching
Running windows MUST match pinned Dock entries using a deterministic 4-tier specificity hierarchy, and ambiguous ties MUST NOT attach a window to an arbitrary pinned slot.

#### Scenario: Multi-profile Chromium browser windows match only their matching profile pin
- **WHEN** two pinned Dock shortcuts target the same browser executable with different `--profile-directory` values and a window opens for one profile
- **THEN** the matcher SHALL award the highest specificity score to the pin whose executable and profile directory both match and SHALL NOT merge windows from another profile into that slot

#### Scenario: Window and process AUMID matching outranks bare executable fallback
- **WHEN** a running window exposes an AppUserModelID matching a pinned entry's AUMID
- **THEN** window-level AUMID match SHALL outrank process-level AUMID match, which SHALL outrank bare executable path match

#### Scenario: Squirrel-launched applications match their pinned launcher stub
- **WHEN** a pinned Dock shortcut points to a Squirrel `Update.exe` launcher stub and the running process executes from a sibling `app-<version>\*.exe` subdirectory
- **THEN** the matcher SHALL associate the running window with the pinned stub instead of spawning a duplicate unpinned Dock icon

#### Scenario: Equal top match score across multiple pins rejects ambiguous merging
- **WHEN** a running window achieves the exact same highest specificity score against two or more distinct pinned slots
- **THEN** the matcher MUST reject the ambiguous match and place the window in the unpinned running zone rather than arbitrarily attaching it to the first matching pin

### Requirement: Drop-to-Launch Bounce Feedback on Non-Running Dock Apps
Dropping files onto a non-running Dock application icon SHALL provide immediate launch bounce feedback consistent with clicking that icon to launch.

#### Scenario: Dropping files onto a non-running desktop or packaged app triggers launch bounce
- **WHEN** the user drops one or more files onto a non-running Dock application icon and `Reduce Motion` is disabled
- **THEN** the shell SHALL invoke file open handoff (using packaged activation for Store/UWP/AppExecLink apps or command-line handoff for desktop executables) and trigger a launch bounce on that Dock slot until the app window appears or the informational bounce timeout elapses

#### Scenario: Dropping files onto an already-running app does not spuriously launch-bounce
- **WHEN** the user drops files onto a Dock icon whose application is already running
- **THEN** the shell SHALL forward the dropped files to that application without starting an unrequested cold-launch bounce
