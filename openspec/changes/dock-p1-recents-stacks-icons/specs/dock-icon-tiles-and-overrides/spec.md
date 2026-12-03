# Spec Delta: Dock Squircle Icon Tiles and Custom Icon Overrides

## Purpose

Visually unifies heterogeneous Windows application icons using continuous squircle tile normalization matching the design baseline and lets users override or reset any Dock item's icon with custom image or executable files.

## ADDED Requirements

### Requirement: Optional Continuous Squircle Icon Tile Normalization
When Squircle Icon Tiles are enabled, extracted application icons MUST be normalized onto uniform `n = 4.0` continuous squircle tiles while leaving utility icons and user-supplied custom icons unobstructed.

#### Scenario: Square icons are clipped to continuous squircle geometry
- **WHEN** Squircle Icon Tiles is enabled and an extracted application icon fills an approximately square bounding box (`aspect delta <= 8%`, opaque fill `> 84%`)
- **THEN** the icon pipeline SHALL clip the icon to a centered `n = 4.0` continuous superellipse mask with subtle unified drop shadow and top-lit hairline rim

#### Scenario: Irregular transparent icons receive a dominant-hue soft gradient tile
- **WHEN** Squircle Icon Tiles is enabled and an extracted application icon has an irregular transparent silhouette
- **THEN** the icon pipeline SHALL sample the icon's dominant hue to render a soft vertical tinted gradient squircle tile (or neutral light gradient for achromatic icons) and center the icon glyph inside it at `76%` scale

#### Scenario: Disabling Squircle Icon Tiles restores raw icons immediately
- **WHEN** the user disables Squircle Icon Tiles in settings
- **THEN** the shell SHALL invalidate cached Dock icons and reload raw extracted icons immediately without restarting

### Requirement: Per-Item Custom Icon Selection and Reset
Users MUST be able to replace any Dock application icon with a custom image, icon, or executable file and later reset it back to the default extracted icon, persisted across restarts.

#### Scenario: Selecting Change Icon applies and persists a custom icon override
- **WHEN** the user right-clicks a Dock application icon, selects "Change Icon…", and picks a valid `.png`, `.ico`, `.jpg`, `.bmp`, `.exe`, `.dll`, or `.lnk` file in the native file picker
- **THEN** the shell SHALL decode the chosen icon (trimming transparent margins and fitting cleanly without adding a tile background for custom images), persist the override path keyed by application identity, and immediately update the Dock icon

#### Scenario: Selecting Reset Icon removes the override and restores default icon
- **WHEN** a Dock application has an active custom icon override and the user selects "Reset Icon" from its context menu
- **THEN** the shell SHALL remove the persisted override entry, invalidate the cached texture, and restore the default extracted icon immediately
