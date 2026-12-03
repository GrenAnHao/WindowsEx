# MenuBar Gestures Specification

## ADDED Requirements

### Requirement: Dual-Mode MenuBar Click and Press-Drag-Release FSM
The MenuBar and its `PopoverWindow` SHALL support both click-to-stay-open and press-drag-release gesture selection with zero flash-close and seamless horizontal title switching.

#### Scenario: Mode 1 quick click-release stays open and allows hover switching
- **WHEN** the user presses a MenuBar title and releases within `< 400 ms` inside the same title
- **THEN** the menu SHALL transition to sticky open state without closing on release, and moving the pointer over adjacent MenuBar titles SHALL switch menus immediately

#### Scenario: Mode 2 press-drag-release executes or cancels cleanly
- **WHEN** the user holds the mouse button down on a MenuBar title, drags down into the open `PopoverWindow`, and releases
- **THEN** enabled items under the pointer SHALL highlight live during the drag, releasing over an enabled item SHALL trigger its confirmation flash and execute it, and releasing outside or over a disabled item SHALL cancel and close with zero commands executed

### Requirement: Fixed Disabled Items and Live Option Alternate Items
Menus SHALL keep disabled items fixed in place and SHALL dynamically swap alternate labels and behaviors whenever `VK_MENU` (`Alt`) is held or released.

#### Scenario: Disabled items stay visible and non-interactive
- **WHEN** a menu item is disabled (`enabled == false`)
- **THEN** it MUST remain rendered dimmed at its fixed slot index, MUST NOT highlight on hover, and MUST ignore clicks and drag-releases

#### Scenario: Live VK_MENU Option alternates across Apple, Window, and Dock menus
- **WHEN** the user holds `Alt` (`VK_MENU`) while a menu is open or being opened
- **THEN** the Apple menu SHALL swap `About` to `System Information…` (`msinfo32.exe`) and remove confirmation ellipses on power/logout commands, the Window menu SHALL swap `Close Window` / `Minimize` to `Close All Windows` / `Minimize All Windows`, and the Dock menu SHALL swap `Hide` to `Hide Others` and `Quit` to red destructive `Force Quit`, reverting live when `Alt` is released

### Requirement: Clock Alt+Click Do Not Disturb and Tahoe Mini Volume HUD
The MenuBar right tray SHALL support instant `Alt+Click` Do Not Disturb toggling on the Clock and a non-activating top-right Tahoe mini Volume HUD.

#### Scenario: Alt+Left-Click on MenuBar Clock toggles Do Not Disturb
- **WHEN** the user holds `Alt` and left-clicks the MenuBar Clock
- **THEN** `do_not_disturb` SHALL toggle without opening Notification Center, and a monochrome moon glyph SHALL appear immediately to the left of the date/time text while active

#### Scenario: Tahoe mini Volume HUD appears without stealing focus
- **WHEN** system volume or mute state changes via keyboard media keys or MenuBar wheel scroll
- **THEN** a compact non-activating (`WS_EX_NOACTIVATE`), click-through (`WS_EX_TRANSPARENT`), `HWND_TOPMOST` Volume HUD SHALL appear below the top-right Control Center anchor showing level/mute state and fade out after `volume_hud_hold_ms` + `volume_hud_fade_ms` without stealing foreground keyboard focus

### Requirement: Global Alt+Tilde Same-App Window Cycling
The global `Alt+~` (`VK_OEM_3`) and `Alt+Shift+~` hotkeys SHALL cycle exclusively across eligible non-minimized, non-hidden, non-fullscreen windows of the foreground application.

#### Scenario: Cycling foreground application windows with Alt+~
- **WHEN** the user presses `Alt+~` (forward) or `Alt+Shift+~` (reverse) while an app with multiple visible, non-minimized, non-hidden, non-fullscreen windows is foreground
- **THEN** focus SHALL cycle strictly among those eligible windows of the same foreground application, skipping minimized (`IsIconic`), hidden, fullscreen, and other applications' windows
