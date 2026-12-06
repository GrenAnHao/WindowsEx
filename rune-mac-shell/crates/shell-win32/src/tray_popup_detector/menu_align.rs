use std::collections::HashSet;

use crate::window_tracker::ScreenRectPx;

use super::constants::{
    TRAY_POPUP_WS_POPUP, WINEVENT_OBJECT_SHOW, WINEVENT_SYSTEM_MENUPOPUPSTART,
};

// ---------------------------------------------------------------------------
// Click-Triggered MenuBar Alignment (`TrayMenuMenubarAlignFsm`) — pure, zero-loop, single-shot
// ---------------------------------------------------------------------------

/// Time window (ms) after a tray click during which newly shown popups / `#32768` menus owned by
/// the clicked process tree are re-aligned below the MenuBar (slow CEF / Electron / Steam /
/// 汽水音乐 / Everything menus can take a few frames to appear).
pub const TRAY_CLICK_MENU_ALIGN_WINDOW_MS: u64 = 350;
/// Maximum popup width (DIP) eligible for MenuBar top-edge alignment (wider windows are real
/// application windows, never menus).
pub const TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP: f32 = 520.0;
/// Gap (physical px) between the MenuBar bottom edge and an aligned popup's new top edge.
pub const TRAY_CLICK_MENU_ALIGN_GAP_PX: i32 = 2;

/// One root-window WinEvent observed after a tray click (`EVENT_OBJECT_SHOW` or
/// `EVENT_SYSTEM_MENUPOPUPSTART`), already resolved to physical geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuAlignEvent {
    pub event: u32,
    pub pid: u32,
    pub hwnd: isize,
    pub rect: ScreenRectPx,
    pub style: u32,
    pub is_maximized: bool,
    /// `true` when the window class is `"#32768"` (native popup menu).
    pub is_menu_class: bool,
    /// `TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP` converted to physical px at the popup's own DPI.
    pub max_width_px: i32,
    pub now_ms: u64,
}

/// Strictly single-shot `SetWindowPos(popup, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)`
/// request emitted by [`TrayMenuMenubarAlignFsm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuAlignMove {
    pub hwnd: isize,
    pub x: i32,
    pub y: i32,
}

/// Pure candidate predicate: a native `#32768` menu, or a `WS_POPUP` top-level popup that is not
/// maximized and narrower than `max_width_px`.
#[inline]
pub fn is_tray_menu_align_candidate(ev: &TrayMenuAlignEvent) -> bool {
    let width = ev.rect.right.saturating_sub(ev.rect.left);
    ev.is_menu_class
        || ((ev.style & TRAY_POPUP_WS_POPUP) != 0 && !ev.is_maximized && width < ev.max_width_px)
}

/// Deterministic, unit-testable alignment state machine armed for one tray click.
///
/// Invariants:
/// - Only `EVENT_OBJECT_SHOW` / `EVENT_SYSTEM_MENUPOPUPSTART` from a pid inside the clicked
///   process tree, within `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` of the click, are considered.
/// - A candidate whose top edge invades the MenuBar strip (`rect.top < menubar.bottom`) and that
///   horizontally overlaps the MenuBar is moved to `(rect.left, menubar.bottom + 2)`.
/// - **Strictly single-shot per `HWND`**: once a window has been moved, every later event
///   (including the `EVENT_OBJECT_LOCATIONCHANGE` our own `SetWindowPos` provokes) is ignored —
///   the move counter can never grow past one per window, so there is no reposition loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuMenubarAlignFsm {
    armed_at_ms: u64,
    tree_pids: HashSet<u32>,
    menubar_rect_px: ScreenRectPx,
    moved: HashSet<isize>,
}

impl TrayMenuMenubarAlignFsm {
    /// Arms a fresh alignment window for `tree_pids` beneath `menubar_rect_px` at `now_ms`.
    pub fn arm(tree_pids: HashSet<u32>, menubar_rect_px: ScreenRectPx, now_ms: u64) -> Self {
        Self {
            armed_at_ms: now_ms,
            tree_pids,
            menubar_rect_px,
            moved: HashSet::new(),
        }
    }

    /// `true` while `now_ms` is still inside the `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` window.
    #[inline]
    pub fn is_within_window(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.armed_at_ms) <= TRAY_CLICK_MENU_ALIGN_WINDOW_MS
    }

    /// Number of single-shot moves emitted so far (diagnostic + zero-loop assertion).
    #[inline]
    pub fn moved_count(&self) -> usize {
        self.moved.len()
    }

    /// `true` once `hwnd` has already been aligned by this FSM.
    #[inline]
    pub fn has_moved(&self, hwnd: isize) -> bool {
        self.moved.contains(&hwnd)
    }

    /// Feeds one WinEvent. Returns the `SetWindowPos` request exactly once per offending window.
    pub fn on_event(&mut self, ev: &TrayMenuAlignEvent) -> Option<TrayMenuAlignMove> {
        if !matches!(
            ev.event,
            WINEVENT_OBJECT_SHOW | WINEVENT_SYSTEM_MENUPOPUPSTART
        ) {
            return None;
        }
        if !self.is_within_window(ev.now_ms) {
            return None;
        }
        if ev.hwnd == 0 || !self.tree_pids.contains(&ev.pid) || self.moved.contains(&ev.hwnd) {
            return None;
        }
        if !is_tray_menu_align_candidate(ev) {
            return None;
        }
        let bar = self.menubar_rect_px;
        if bar.is_empty() || ev.rect.is_empty() {
            return None;
        }
        // Only a popup whose top edge invades the MenuBar strip needs moving.
        if ev.rect.top >= bar.bottom {
            return None;
        }
        // ...and it must horizontally overlap the MenuBar of the clicked monitor.
        if ev.rect.right <= bar.left || ev.rect.left >= bar.right {
            return None;
        }
        self.moved.insert(ev.hwnd);
        Some(TrayMenuAlignMove {
            hwnd: ev.hwnd,
            x: ev.rect.left,
            y: bar.bottom + TRAY_CLICK_MENU_ALIGN_GAP_PX,
        })
    }
}
