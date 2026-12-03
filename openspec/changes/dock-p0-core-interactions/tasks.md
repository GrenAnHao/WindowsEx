# Tasks: Dock Batch 1 (P0) — Core Drag-Reorder, Auto-Shrink, Presence Transitions, and App Matching

## 1. Pinned Reorder Persistence & 4-Tier App Matching (`shell-win32`)

- [x] 1.1 Add `PinStore::move_pin(from_idx, to_idx)` with atomic JSON persistence in `crates/shell-win32/src/dock_store.rs` and verify with unit tests covering valid swaps, no-op identical indices, out-of-bounds rejection, and disk round-trip persistence (`cargo test -p shell-win32 pin_store`).
- [x] 1.2 Implement 4-tier anti-ambiguity `pinned_match_score` (Chromium profile + exe > window AUMID > process AUMID > exe / Squirrel `Update.exe` launcher stub) and tie rejection in `crates/shell-win32/src/window_tracker.rs` (`DockOrderTracker::merge`), verifying with unit tests in `crates/shell-win32/tests/dock_slot_order.rs` covering multi-profile browsers, Squirrel `app-x.y.z` processes, and ambiguous tie fallback (`cargo test -p shell-win32 --test dock_slot_order`).

## 2. Auto-Shrink Geometry & Slot Presence Transitions (`shell-ui`)

- [x] 2.1 Add auto-shrink constants (`DOCK_MIN_ICON_SIZE_DIP = 24.0`, `DOCK_SCREEN_EDGE_MARGIN_DIP = 16.0`, `DOCK_DRAG_OUT_THRESHOLD_DIP = 60.0`) in `crates/shell-ui/src/tokens.rs` and implement `DockScaleMetrics::for_monitor` in `crates/shell-ui/src/dock.rs`, verifying concentricity (`|R_outer - (R_inner + Padding)| <= 1.0 DIP`) and flat dot baseline across 10..40 items with unit tests (`cargo test -p shell-ui`).
- [x] 2.2 Add `presence: f32` and `leaving: bool` slot motion fields to `DockMotionSlot` / `DockState` in `crates/shell-ui/src/state.rs` and integrate width/opacity interpolation and `Reduce Motion` instant-snap in `dock_poll` and `dock_view`, verifying smooth convergence to 0 idle wakeups and hit-test exclusion of leaving slots (`cargo test -p shell-ui && cargo test -p shell-win32 --test resource_soak settled_dock`).

## 3. Dock Pointer Drag Capture & Drag-Reorder / Drag-Out UI (`shell-compositor`, `shell-ui`, `shell-app`)

- [x] 3.1 Extend `ClickThroughSubclass` in `crates/shell-compositor/src/hit_test.rs` to support safe `SetCapture` / `ReleaseCapture` during Dock pointer drags while unconditionally releasing on `WM_LBUTTONUP`, `WM_CAPTURECHANGED`, and `WM_CANCELMODE`, verified by unit tests in `crates/shell-compositor/tests/compositor_fixes.rs` (`cargo test -p shell-compositor`).
- [x] 3.2 Implement `DockDragState` in `crates/shell-ui/src/state.rs` and `crates/shell-ui/src/dock.rs` (`> 8.0 DIP` threshold, pinned-only midpoint swap clamping within `0..pinned_count`, elevated top-layer rendering, `> 60.0 DIP` upward drag-out `0.45` opacity cue, tooltip suppression, and `Reduce Motion` snap), verified by unit tests and headless GPU snapshot probes in `crates/shell-ui/tests/visual_baseline.rs` (`cargo test -p shell-ui --test visual_baseline`).
- [x] 3.3 Wire drag-reorder (`PinStore::move_pin`), drag-out unpin (`PinStore::unpin_app`), long-press cancellation on drag start, dynamic shrunk layout (`ShellWindowLayout` + `HostBackdropController`), and drop-to-launch bounce feedback on non-running apps in `crates/shell-app/src/main.rs`, `layout.rs`, and `state.rs`, verifying with `cargo test -p shell-app`.

## 4. Integration, Visual & Regression Gate

- [x] 4.1 Run full workspace verification (`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo build --workspace --release`) and inspect headless GPU PNG snapshots of shrunk and mid-drag Dock states to confirm zero clipping, zero shadow halo, and `<= 1px` alignment error.
