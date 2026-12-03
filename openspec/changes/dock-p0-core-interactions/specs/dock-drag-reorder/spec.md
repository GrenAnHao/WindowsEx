# Spec Delta: Dock Drag Reorder and Drag-Out Unpin

## Purpose

Allows users to directly reorganize pinned applications on the floating Dock by horizontal dragging and to remove pinned items by dragging them above the Dock pill, with atomic persistence and full compatibility with click and long-press gestures.

## ADDED Requirements

### Requirement: Pinned Dock Slot Horizontal Drag-to-Reorder
Users MUST be able to drag any pinned application icon horizontally across the pinned zone to change its slot order, and the updated order SHALL persist across restarts.

#### Scenario: Dragging a pinned icon past an adjacent pinned icon swaps slots immediately
- **WHEN** the user presses the primary pointer button on a pinned Dock icon and drags horizontally by more than `8.0 DIP` across the midpoint of an adjacent pinned icon
- **THEN** the Dock SHALL immediately reorder the dragged icon into the crossed pinned slot, render the dragged icon above sibling icons during the drag, and suppress the hover tooltip until release

#### Scenario: Releasing a reordered pinned icon persists the new slot sequence atomically
- **WHEN** the user releases the pointer after dragging a pinned icon to a different pinned index inside the Dock
- **THEN** the shell SHALL atomically write the updated pinned order to persistent storage so subsequent window refreshes and process restarts preserve the new order

#### Scenario: Dragging never crosses into unpinned running apps or the Recycle Bin
- **WHEN** the user drags a pinned icon past the rightmost pinned slot toward unpinned running icons, the divider, or the Recycle Bin
- **THEN** the target index SHALL clamp strictly within the pinned range (`0..pinned_count`) and unpinned running apps or the Recycle Bin MUST NOT change relative position

### Requirement: Drag-Out Above Dock Pill to Unpin
Dragging a pinned application icon sufficiently above the Dock capsule and releasing MUST remove the application from pinned storage while keeping any running windows tracked as an unpinned entry.

#### Scenario: Dragging above the removal threshold shows translucent removal feedback
- **WHEN** the user drags a pinned Dock icon vertically so the pointer rises more than `60.0 DIP` above the top edge of the resting Dock pill
- **THEN** the Dock SHALL indicate pending removal by reducing the dragged icon opacity to `0.45` without moving the running-indicator baseline

#### Scenario: Releasing beyond the removal threshold unpins the application
- **WHEN** the user releases the pointer while the dragged pinned icon is in the pending removal state
- **THEN** the shell SHALL remove the item from pinned storage atomically, and if the application has no live windows it SHALL exit the Dock while if it is running it SHALL transition into the unpinned running zone

#### Scenario: Returning below the threshold before release cancels unpinning
- **WHEN** the user drags a pinned icon above the `60.0 DIP` removal threshold and then moves the pointer back below the threshold before releasing
- **THEN** the icon SHALL restore full drag opacity and releasing SHALL keep the application pinned at its current slot

### Requirement: Gesture Arbitration with Click, Long-Press, and Reduce Motion
Drag gestures MUST cleanly arbitrate with normal left-click activation, `450 ms` long-press context menus, and `Reduce Motion`.

#### Scenario: Movement below threshold preserves click and long-press behavior
- **WHEN** the user presses a pinned icon and moves the pointer `<= 8.0 DIP` before releasing or holding for `450 ms`
- **THEN** the Dock MUST NOT enter drag mode and SHALL execute normal left-click activation on release or open the context menu at `450 ms`

#### Scenario: Entering drag mode cancels pending long-press and suppresses click activation
- **WHEN** pointer movement exceeds `8.0 DIP` during a press on a pinned icon
- **THEN** any pending `450 ms` long-press timer SHALL cancel immediately and releasing the pointer MUST NOT activate, minimize, or launch the application

#### Scenario: Drag reorder respects Reduce Motion
- **WHEN** `Reduce Motion` is active and a pinned icon crosses an adjacent slot during drag
- **THEN** sibling icons SHALL snap directly to their updated horizontal positions without animated sliding
