# Proposal: Dock Batch 1 (P0) — Core Drag-Reorder, Auto-Shrink, Presence Transitions, and App Matching

## Why

`rune-mac-shell` already implements the six-branch macOS Dock click FSM, Genie minimize/restore, unread badges, OLE drag-and-drop (including packaged UWP `ActivateForFile` and Recycle Bin drops), and zero-I/O background tracking, but four core daily-driver ergonomics remain incomplete: users cannot drag pinned Dock icons to reorder or unpin them, opening many apps can exceed monitor width because resting icon size is fixed at `44.0 DIP`, adding or closing apps snaps abruptly without slot presence transitions, and multi-profile browsers or Squirrel-launched apps (e.g., Discord/Slack `Update.exe`) can mis-group onto ambiguous Dock slots. Addressing these P0 gaps first establishes a rock-solid, macOS-authentic foundation before layering Recents, Stacks, and multi-monitor Dock features.

## What Changes

- Add direct pointer drag-to-reorder across pinned Dock slots (`0..pinned.len()`) with live neighbor swapping, elevated dragged-icon rendering, and atomic persistence back to `dock_pins.json`, plus drag-out-to-unpin when lifted past `60.0 DIP` above the Dock pill's top edge.
- Add automatic screen-width overflow shrinking (`auto-shrink`) that dynamically scales down resting Dock icon size, inter-icon gap, and pill geometry when total item count approaches monitor width (`16.0 DIP` symmetric screen margins), while preserving concentric corner radii (`|R_outer - (R_inner + Padding)| <= 1.0 DIP`) and `>= 20.0 DIP` transparent shadow headroom.
- Add smooth slot presence entrance/exit transitions (`presence: 0.0 <-> 1.0`) when unpinned running apps appear or close and when pinned items are removed, collapsing cleanly to instant snap under `Reduce Motion`.
- Upgrade window-to-Dock slot matching to a deterministic 4-tier anti-ambiguity scorer (exe + Chromium profile > window AUMID > process AUMID > exe / Squirrel launcher directory ownership, rejecting ties) and close the drop-to-launch feedback loop so dropping files onto a non-running app triggers launch bounce consistently across desktop and packaged apps.

## Capabilities

### New Capabilities
- `dock-drag-reorder`: Direct pointer dragging to reorder pinned Dock slots with atomic persistence and drag-out above the pill to unpin without interfering with `450ms` long-press or left-click semantics.
- `dock-autoshrink-and-presence`: Automatic screen-width overflow icon shrinking preserving concentric geometry and smooth slot entrance/exit presence transitions with Reduce Motion compliance.
- `dock-app-matching-and-drop-feedback`: Deterministic 4-tier window-to-slot identity matching (supporting multi-profile browsers and Squirrel launchers) and drop-to-launch visual bounce feedback.

### Modified Capabilities
<!-- None: no baseline specs exist under openspec/specs/ yet. -->

## Impact

- **`crates/shell-win32`**: `dock_store.rs` (`PinStore::move_pin` / reorder persistence), `window_tracker.rs` (4-tier `match_score`, Squirrel launcher path resolver, tie rejection).
- **`crates/shell-compositor`**: `hit_test.rs` (Dock pointer drag capture / release coordination without breaking `WM_NCHITTEST` click-through or `450ms` long-press).
- **`crates/shell-ui`**: `tokens.rs` (auto-shrink bounds & drag-out thresholds), `state.rs` & `dock.rs` (`DockState` drag state, `presence` interpolation, dynamic scaled pill/fisheye geometry, flat running-dot baseline preservation).
- **`crates/shell-app`**: `main.rs`, `layout.rs`, `state.rs` (wiring drag reorder/unpin persistence, dynamic scaled layout & hit regions, drop-to-launch bounce trigger).
- **Non-Negotiable Invariants Preserved**: Zero `ABE_BOTTOM` AppBar usage, immutable pinned slot indices on launch/focus/close (mutated ONLY on explicit user drag/pin/unpin), zero idle I/O and 0 FPS idle rendering.
