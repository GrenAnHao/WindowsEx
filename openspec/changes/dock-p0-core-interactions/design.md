# Design: Dock Batch 1 (P0) — Core Drag-Reorder, Auto-Shrink, Presence Transitions, and App Matching

## Context

See `proposal.md` for motivation. Currently in `rune-mac-shell`:
- `shell-compositor/src/hit_test.rs` (`ClickThroughSubclass`) already emits `DockSurfaceEvent::{PointerDown, PointerMove, PointerUp, LongPress, DropFiles, PointerLeave}`.
- `shell-win32/src/dock_store.rs` (`PinStore`) stores pinned entries in `%APPDATA%\rune-mac-shell\dock_pins.json` with atomic write helpers, exposing `pin_app` and `unpin_app` but no `move_pin` reorder operation.
- `shell-ui/src/dock.rs` and `shell-app/src/layout.rs` compute resting pill width using constant `DOCK_ICON_BASE_SIZE_DIP = 44.0` and bucketed centered SwapChain widths, capped at `monitor_width_dip`, without shrinking icon size when `resting_w > monitor_width_dip - 32.0`.
- `shell-win32/src/drop_target.rs` ALREADY implements full OLE `IDropTarget`, `SHFileOperationW` recycling, and `IApplicationActivationManager::ActivateForFile` for packaged UWP/AppExecLink apps (`open_files_with_target`), so Batch 1 does not need to rebuild OLE drop infrastructure—only wire launch bounce feedback on non-running targets and strengthen matching.
- Non-negotiable constraints: zero `ABE_BOTTOM` AppBar usage; immutable pinned slot order on launch/focus/close; `|R_outer - (R_inner + Padding)| <= 1.0 DIP`; `>= 20.0 DIP` `HTTRANSPARENT` outer shadow margin; flat `4x4 DIP` running-dot baseline; 0 idle I/O and 0 FPS when settled.

## Goals / Non-Goals

**Goals:**
- Support tactile, zero-flicker horizontal drag-to-reorder and vertical drag-out-to-unpin for pinned Dock slots (`0..pinned.len()`), persisted atomically via `PinStore`.
- Guarantee the Dock never clips off-screen at any monitor width or app count via deterministic auto-shrink that preserves concentric squircle geometry.
- Animate unpinned entrance and departing exit slots smoothly via `presence` (`0.0 <-> 1.0`) while collapsing cleanly under `Reduce Motion` and settling to 0 FPS.
- Upgrade `DockOrderTracker` window matching to 4-tier specificity scoring with Squirrel `Update.exe` launcher recognition and tie rejection.

**Non-Goals:**
- Particle poof animations on drag-out removal (simple `0.45` alpha pending indicator + `presence -> 0` collapse on release, matching `MacDock` simplicity and GPU budget).
- Dragging unpinned running apps into the pinned section in Batch 1 (can be layered later; Batch 1 keeps pinned-zone reordering strict and predictable).
- Recent Apps, Downloads Stack, Squircle Icon Tiles, Custom Icon Overrides, Window Fan, or Secondary Docks (scoped to Batches 2 and 3).

## Decisions

### 1. Drag State Ownership and Pointer Capture
- **Decision:** Add lightweight pointer-drag capture inside `ClickThroughSubclass` (`crates/shell-compositor/src/hit_test.rs`) coordinated with a pure FSM in `shell-ui` (`DockDragState` inside `DockState`). On `WM_LBUTTONDOWN` over a pinned slot, `shell-app` records candidate press `(slot_index, app_id, press_x_dip, press_y_dip)`. Once `|dx| > 8.0 || |dy| > 8.0`, `DockState` enters `DragActive`, cancels the pending `450ms` long-press timer, engages `SetCapture` on the Dock HWND (released unconditionally on `WM_LBUTTONUP`, `WM_CAPTURECHANGED`, or `WM_CANCELMODE`), and suppresses hover tooltips.
- **Horizontal swap rule:** Compute each pinned slot's resting center X (independent of fisheye expansion to avoid oscillation) and swap `drag_idx` with neighbor `j` as soon as `pointer_x_dip` crosses `slot_center_x(j)`. Keep the dragged icon's visual X tracking `pointer_x_dip` (clamped horizontally inside the Dock window) and render it in a top layer after sibling icons.
- **Drag-out threshold:** If `pointer_y_dip < pill_top_y_dip - 60.0` (`DOCK_DRAG_OUT_THRESHOLD_DIP = 60.0`), mark `pending_unpin = true` and render dragged icon alpha at `0.45`; moving back below the threshold clears `pending_unpin`.
- **Rationale / Alternatives:** Handling drag inside `ClickThroughSubclass` + `DockState` avoids spawning an auxiliary floating drag window (which would introduce DComp swapchain allocation and focus/Z-order edge cases) and keeps `WM_NCHITTEST` clean. Calling `PinStore::move_pin` / `unpin_app` only on `PointerUp` guarantees a single atomic disk write per gesture (zero mid-drag disk I/O).

### 2. Auto-Shrink Geometry Scaling & Concentricity Preservation
- **Decision:** Introduce `DockScaleMetrics::for_monitor(base_icon_dip, slot_count, has_divider, monitor_width_dip)` in `crates/shell-ui/src/dock.rs` (backed by constants in `tokens.rs`).
  - Available resting capsule budget: `max_pill_w = (monitor_width_dip - 32.0).max(240.0)` (reserving `16.0 DIP` left/right screen margin, while ensuring the outer window still holds `>= 20.0 DIP` transparent shadow headroom by capping pill width at `monitor_width_dip - 40.0` when needed).
  - Solve `effective_icon_dip = ((max_pill_w - pad_x * 2.0 - divider_extra) / (total_slots + (total_slots - 1) * gap_ratio)).floor().clamp(24.0, base_icon_dip)` where `gap_ratio = 6.0 / 44.0` (`~0.136`).
  - Scale `icon_radius = (effective_icon_dip * (10.0 / 44.0)).clamp(6.0, 10.0)`, keep `pad_top = 8.0` (or scale proportionally only when `effective_icon_dip < 34.0`), and compute `pill_radius = icon_radius + pad_top` so `|R_outer - (R_inner + Padding)| == 0.0 <= 1.0 DIP` at EVERY shrunk size.
  - Propagate `effective_icon_dip` through `compute_dock_pill_bounds_with_trash`, `compute_dock_fisheye_with_envelope`, `DockState`, `shell-app/src/layout.rs`, and `HostBackdropController::update_region` so glass clip, hit-test regions, and rendered pill align to `<= 1px`.
- **Rationale / Alternatives:** Keeping a hardcoded `44.0 DIP` and clamping only the window width causes outer icons and the Recycle Bin to clip off-screen once ~25+ apps are open on 1080p/150% displays. Parametric scaling from one pure `DockScaleMetrics` struct eliminates drift between layout, UI, hit-testing, and DirectComposition backdrop clip.

### 3. Slot Presence Transitions (`presence: 0.0 <-> 1.0`)
- **Decision:** Add `presence: f32` (default `1.0`) and `leaving: bool` (default `false`) to `DockMotionSlot` in `crates/shell-ui/src/state.rs`.
  - When `DockState::set_items` diffs previous vs incoming `app_id` lists:
    - Newly added unpinned items initialize `presence = 0.0` (or `1.0` under `Reduce Motion`).
    - Removed non-pinned items (or unpinned non-running items) are retained in-place as `leaving = true` tombstones until `presence < 0.02`, at which point `dock_poll` prunes them and notifies `ShellRuntime` to recompute layout width if needed.
  - Each frame in `dock_poll(dt)`: advance `presence` via frame-rate-independent exponential smoothing `1.0 - (-dt * 9.0).exp()` (snapping within `0.002` to target so `dock_poll` returns `false` and Rune returns to 0 FPS immediately).
  - Horizontal width contribution of slot `i` is `scaled_icon_width * presence`, and icon opacity scales by `presence`. Leaving slots are skipped in click/hover/drop hit-testing.
- **Rationale:** Matches `MacDock`'s smooth slot width animation while keeping Rune's analytic zero-idle-wakeup contract (`settled_dock_and_popover_emit_zero_idle_wakeups`).

### 4. Four-Tier Window-to-Pinned Matching & Squirrel Stub Resolution
- **Decision:** Refactor `DockOrderTracker::merge` in `crates/shell-win32/src/window_tracker.rs` to evaluate `pinned_match_score(pin, win) -> u8`:
  - `4`: Same normalized executable stem/path AND both expose matching non-empty `profile_directory`.
  - `3`: `win.window_aumid` equals `pin.app_id` (case-insensitive normalized).
  - `2`: `win.window_aumid` is `None` and `win.process_aumid` matches `pin.app_id`.
  - `1`: Normalized executable path matches OR Squirrel launcher resolution matches (`pin.exe_path` ends with `update.exe` inside directory `D` and `win.exe_path` resides in `D\app-*\*.exe`, matching the `--processStart <exe>` argument when present).
  - Select the unique maximum-scoring pinned index (`best_pinned_match`); if two or more pins tie for the max score, return `None` so the window lands cleanly in the unpinned zone without mis-attributing it.
- **Drop-to-Launch Bounce:** In `crates/shell-app/src/main.rs` (`DropTargetEvent::Drop` handler for app slots), check `!entry.is_running && !runtime.effective_reduce_motion()` and trigger `state.start_launch_bounce(slot_index)` immediately upon dispatching `open_files_with_target`.

## Risks / Trade-offs

- **[Risk] `SetCapture` stuck if Dock hides during drag (e.g., fullscreen transition or Escape hotkey)** → **Mitigation:** Always release capture in `WM_CAPTURECHANGED`, `WM_CANCELMODE`, `PointerLeave` (when button up), fullscreen hide, and `Escape` key handling, resetting `DockDragState` cleanly without mutating `dock_pins.json`.
- **[Risk] Auto-shrink changing `DOCK_PILL_HEIGHT_DIP` could mismatch `usable_desktop_rect()` or `PopoverAnchor::AboveDock`** → **Mitigation:** Expose `current_dock_pill_height_dip()` on `ShellRuntime` / `ShellWindowLayout` and compute `usable_desktop_rect()` and popover anchors dynamically from the active shrunk metrics (resting height stays `64.0 DIP` whenever `effective_icon_dip == 44.0`).
- **[Risk] Leaving tombstone slots shifting indices for `WindowTracker` callbacks** → **Mitigation:** Keep `DockState::live_items()` vs visual slots keyed by `app_id`, and map every click/context-menu/drop callback through stable `app_id` rather than raw visual index when `leaving` slots exist.
- **[Risk] Squirrel `Update.exe` false positives when multiple apps share a parent directory** → **Mitigation:** Parse `--processStart` target executable from `.lnk` arguments when available; fall back to immediate `D\app-*\` parent directory containment only when unambiguous (ties return `None`).

## Migration Plan

No breaking data schema changes: `dock_pins.json` format remains 100% backward compatible (reordering simply writes the existing array in the new order). All changes are additive and reversible per crate.
