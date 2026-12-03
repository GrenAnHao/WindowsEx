# Dock Window Fan Specification

## Purpose

Defines the hover-dwell multi-window preview and selection flyout anchored above Dock application icons that represent two or more open windows, enabling rapid visual window switching and Genie restore without stealing foreground focus.

## ADDED Requirements

### Requirement: Hover-dwell trigger for multi-window Dock icons
Hovering continuously over a Dock application icon that owns two or more tracked windows for the configured dwell duration (default `400 ms` in motion configuration) SHALL open a non-activating frosted-glass Window Fan flyout above that icon once per hover visit. Hovering over non-running or single-window Dock icons SHALL NOT open the Window Fan.

#### Scenario: Dwell over multi-window application opens Window Fan
- **WHEN** an application on the Dock has three open windows and the pointer remains over its Dock icon for at least the configured dwell duration
- **THEN** a frosted-glass Window Fan flyout opens centered above that Dock icon displaying cards for all three windows without stealing keyboard focus from the current foreground application

#### Scenario: Dwell over single-window or non-running icon does not trigger fan
- **WHEN** the pointer dwells for `1000 ms` over a Dock icon with zero or one open window
- **THEN** no Window Fan flyout is opened

#### Scenario: Fan opens at most once per hover visit
- **WHEN** the user dismisses an open Window Fan while keeping the pointer stationary over the same Dock icon
- **THEN** the Window Fan does not reopen until the pointer leaves that icon slot and enters it again

### Requirement: Window preview card presentation and selection
Each card in the Window Fan SHALL present the window title, a downscaled window preview thumbnail (or clean application-icon fallback when window capture is unavailable), and visual distinction for active versus minimized state. Clicking a visible window card SHALL activate and focus that exact window, clicking a minimized window card SHALL restore and focus it through the shell's Genie restore animation (or instant restore under Reduce Motion), and both actions SHALL close the Window Fan.

#### Scenario: Clicking a visible window card activates that specific window
- **WHEN** the Window Fan displays two non-minimized windows of an application and the user clicks the background window's card
- **THEN** that specific window is brought to the foreground and focused, and the Window Fan closes immediately

#### Scenario: Clicking a minimized window card restores via Genie
- **WHEN** the user clicks a Window Fan card representing a minimized window while `Reduce Motion` is disabled
- **THEN** the shell plays the Genie unminimize transition from the Dock icon to that window's restore bounds, focuses the window, and closes the Window Fan

#### Scenario: Capture-blocked window renders clean fallback card
- **WHEN** a tracked window cannot provide a bitmap thumbnail due to UIPI or protected-content restrictions
- **THEN** its Window Fan card displays the application icon and window title cleanly without blank black artifacts or stalling other cards

### Requirement: Seamless pointer transition and automatic suppression
Moving the pointer from the triggering Dock icon into the open Window Fan flyout SHALL keep the flyout open across the vertical gap via a brief seam grace window. Leaving both the Dock icon and the flyout, clicking the Dock icon, starting a drag operation, opening any context menu, or pressing `Escape` SHALL immediately close or suppress the Window Fan.

#### Scenario: Pointer crosses gap from Dock icon into Window Fan
- **WHEN** the Window Fan is open above a Dock icon and the user moves the pointer upward into a preview card within the seam grace window
- **THEN** the Window Fan remains open and highlights the hovered preview card

#### Scenario: Dragging or opening a context menu suppresses Window Fan
- **WHEN** the user begins dragging a Dock icon or opens a right-click context menu on the Dock
- **THEN** any active Window Fan closes immediately and dwell triggering remains suppressed until the drag or menu completes

### Requirement: Focus preservation and Reduce Motion compliance
Opening or hovering the Window Fan SHALL NOT activate the flyout window or disturb text input focus in the active foreground application. When `Reduce Motion` is enabled, Window Fan appearance and dismissal SHALL use an instant snap or a pure opacity fade of `<= 80 ms`.

#### Scenario: Opening Window Fan preserves foreground input focus
- **WHEN** the user is typing in a foreground text editor and moves the pointer over a multi-window Dock icon long enough to open the Window Fan
- **THEN** the foreground text editor remains the active focused window and continues receiving keyboard input

#### Scenario: Reduce Motion collapses Window Fan transition
- **WHEN** `Reduce Motion` is enabled and the Window Fan opens or closes
- **THEN** the flyout transitions via instant snap or pure opacity fade lasting `<= 80 ms` with no slide or spring travel
