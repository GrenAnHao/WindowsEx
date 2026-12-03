# Dock Apps Launcher Specification

## Purpose

Defines the pinnable Dock Apps launcher icon and its frosted-glass floating application browser window, providing mouse-driven access to installed applications with category filtering, instant bilingual and Pinyin search, recent launch history, and Pin to Dock integration.

## ADDED Requirements

### Requirement: Pinnable Dock Apps launcher icon
When the Apps launcher entry is enabled, the Dock SHALL display a virtual pinned Apps launcher icon featuring a continuous-squircle 3×3 colorful grid glyph. Clicking the icon SHALL toggle the floating Apps browser window, dragging the icon SHALL reorder it among pinned Dock slots, and the user SHALL be able to hide or re-enable it via Dock context menu or settings.

#### Scenario: Clicking Apps launcher icon toggles the floating browser
- **WHEN** the Apps browser window is closed and the user clicks the Apps launcher icon on the Dock
- **THEN** the floating frosted-glass Apps browser opens centered above the Dock and receives keyboard focus; clicking the Dock icon again closes it

#### Scenario: User reorders or removes the Apps launcher icon
- **WHEN** the user drags the Apps launcher icon to a new pinned slot index or unpins it from its context menu
- **THEN** the new pinned index or hidden preference is persisted across restarts and can be re-enabled from the Dock blank-area menu or settings

### Requirement: Frosted-glass Apps browser and instant bilingual search
Opening the Apps browser SHALL present a focusable frosted-glass floating window populated from the shell's existing application index without performing a redundant filesystem rescan on open. Typing immediately SHALL filter displayed applications in real time using substring, fuzzy, and Chinese Pinyin initial matching, and pressing `Escape` or clicking outside SHALL dismiss the window.

#### Scenario: Instant Pinyin and fuzzy search filters apps without rescanning disk
- **WHEN** the Apps browser opens and the user immediately types a partial English name or Chinese Pinyin initials
- **THEN** the application grid filters immediately from the in-memory index with zero filesystem directory traversal on open

#### Scenario: Escape or outside click dismisses the Apps browser
- **WHEN** the Apps browser is open and the user presses `Escape` or clicks an external desktop window
- **THEN** the Apps browser closes immediately and restores focus cleanly without disturbing running applications

### Requirement: Category filtering and recent launches row
The Apps browser SHALL provide category filter chips (including All and grouped application categories) and a dedicated Recently Launched row showing up to 6 most recently launched applications persisted across restarts. Clicking or pressing `Enter` on an application tile SHALL launch that application, record it in recent launcher history, and close the Apps browser.

#### Scenario: Filtering by category narrows displayed grid
- **WHEN** the user clicks a category filter chip other than All in the Apps browser
- **THEN** only applications classified under that category are shown in the grid until All is selected or a search query overrides filtering

#### Scenario: Launching an application updates recent history and closes browser
- **WHEN** the user activates an application tile in the Apps browser
- **THEN** the application is launched, moved to the front of the Recently Launched row (capped at 6 entries and persisted), and the Apps browser closes

### Requirement: Keyboard navigation, scrolling, Pin to Dock, and idle GPU release
The Apps browser SHALL support arrow-key grid navigation, `Enter` launch, mouse-wheel scrolling for overflowing grids, and a per-tile right-click action to Pin to Dock or Unpin from Dock that updates the live Dock immediately. While closed, the Apps browser SHALL release its GPU framebuffer and render at `0 FPS`.

#### Scenario: Right-click pins an application directly to the Dock
- **WHEN** the user right-clicks an unpinned application tile inside the Apps browser and selects "Pin to Dock"
- **THEN** the application is immediately appended to the Dock's pinned zone and persisted without closing or corrupting existing pinned slots

#### Scenario: Closed Apps browser holds zero GPU framebuffer overhead
- **WHEN** the Apps browser is dismissed
- **THEN** its GPU surface and framebuffer are released and its render loop remains idle at `0 FPS` until reopened
