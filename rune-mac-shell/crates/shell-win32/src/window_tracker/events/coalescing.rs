//! Event classification predicates, frame coalescer, geometry coalescer, and flash resolution.

use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
#[cfg(test)]
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_MOVESIZEEND,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    HSHELL_HIGHBIT, HSHELL_REDRAW, HSHELL_WINDOWACTIVATED, IsWindow, OBJID_WINDOW, WM_USER,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use super::super::enumerate::DockSnapshot;

pub(super) const WM_TRACKER_REFRESH: u32 = WM_USER + 0x201;
pub(in super::super) const WM_TRACKER_WINEVENT: u32 = WM_USER + 0x202;
pub(in super::super) const WM_TRACKER_GEOMETRY: u32 = WM_USER + 0x203;
pub(in super::super) const WM_TRACKER_SHELL_CHANGE: u32 = WM_USER + 0x204;
pub(in super::super) const REFRESH_TIMER_ID: usize = 1;
pub(in super::super) const GEOMETRY_TIMER_ID: usize = 3;
pub(super) const SHELL_CHANGE_TIMER_ID: usize = 4;
pub(super) const SHELL_CHANGE_FOLLOWUP_TIMER_ID: usize = 6;
pub(super) const FRAME_COALESCE_TIMER_ID: usize = 8;
pub(super) const SINGLE_REPROBE_TIMER_ID: usize = 9;
pub(super) const RECONCILE_TIMER_ID: usize = 10;
pub(super) const REFRESH_DEBOUNCE_MS: u32 = 45;
pub(in super::super) const GEOMETRY_COALESCE_MS: u32 = 40;
pub(super) const SHELL_CHANGE_COALESCE_MS: u32 = 25;
pub(super) const SHELL_CHANGE_FOLLOWUP_MS: u32 = 180;
/// Single-HWND deferred re-probe delay (`60 ms`) strictly for newly shown UWP
/// `ApplicationFrameWindow` hosts whose child `CoreWindow` mounts shortly after `EVENT_OBJECT_SHOW`.
pub(super) const SINGLE_REPROBE_DELAY_MS: u32 = 60;
/// Low-frequency baseline reconciliation interval (`15 s`) catching UIPI-shielded High-IL windows
/// or silent virtual-desktop cloak transitions without ever firing on window close.
pub(super) const LOW_FREQ_RECONCILE_MS: u32 = 15_000;
/// Single-frame coalescing window (`16 ms`, ~60 Hz) merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND`
/// into a single state evaluation with trailing-edge delivery so the final state is never lost.
pub const WINEVENT_FRAME_COALESCE_MS: u32 = 16;
pub(super) const FRAME_BIT_FOREGROUND: u32 = 1 << 0;
const FRAME_BIT_MINIMIZE_START: u32 = 1 << 1;
const FRAME_BIT_MINIMIZE_END: u32 = 1 << 2;
pub(in super::super) const HSHELL_RUDEAPPACTIVATED: u32 = HSHELL_WINDOWACTIVATED | HSHELL_HIGHBIT;
pub(super) const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;

/// Exact Win32 `SHELLHOOK` code for window attention flash (`HSHELL_REDRAW | HSHELL_HIGHBIT == 0x8006`).
pub const HSHELL_FLASH_CODE: u32 = HSHELL_FLASH;

/// Returns `true` strictly when a `SHELLHOOK` code is exact `HSHELL_FLASH` (`0x8006`),
/// rejecting plain `HSHELL_REDRAW` (`0x0006`) and all other shell hook codes.
#[inline]
pub const fn is_shell_flash_code(code: u32) -> bool {
    code == HSHELL_FLASH
}

/// Attention flash event emitted when a non-foreground window triggers exact `HSHELL_FLASH` (`0x8006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFlashEvent {
    pub hwnd: isize,
    /// Resolved Dock `app_id` owning `hwnd` if currently present in the live [`DockSnapshot`].
    pub app_id: Option<String>,
}

/// Resolves an incoming `HSHELL_FLASH` (`0x8006`) target `hwnd` against `snapshot`.
///
/// Returns `None` when `hwnd == 0`, when `hwnd` is the current foreground window, or when the
/// owning Dock app is already active/foreground (suppressing foreground flash noise).
pub fn resolve_flash_event_for_snapshot(
    snapshot: &DockSnapshot,
    hwnd: isize,
) -> Option<WindowFlashEvent> {
    if hwnd == 0 || snapshot.foreground.hwnd == hwnd {
        return None;
    }
    if let Some(app) = snapshot.apps.iter().find(|a| a.hwnds.contains(&hwnd)) {
        if app.is_active {
            return None;
        }
        return Some(WindowFlashEvent {
            hwnd,
            app_id: Some(app.app_id.clone()),
        });
    }
    Some(WindowFlashEvent { hwnd, app_id: None })
}

/// Returns `true` for the focus / minimize-transition WinEvents (`EVENT_SYSTEM_MINIMIZESTART`,
/// `EVENT_SYSTEM_MINIMIZEEND`, `EVENT_SYSTEM_FOREGROUND`) that arrive in rapid same-frame bursts
/// (`< 16 ms`) and must be coalesced into a single evaluation.
#[inline]
pub const fn is_focus_or_minimize_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND | EVENT_SYSTEM_FOREGROUND
    )
}

#[inline]
pub(super) const fn frame_event_bit(event: u32) -> u32 {
    match event {
        EVENT_SYSTEM_FOREGROUND => FRAME_BIT_FOREGROUND,
        EVENT_SYSTEM_MINIMIZESTART => FRAME_BIT_MINIMIZE_START,
        EVENT_SYSTEM_MINIMIZEEND => FRAME_BIT_MINIMIZE_END,
        _ => 0,
    }
}

/// Aggregated flags merged inside a single `< 16 ms` WinEvent frame coalescing window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoalescedWinEventBatch {
    pub foreground: bool,
    pub minimize_start: bool,
    pub minimize_end: bool,
    pub last_foreground_hwnd: isize,
    pub merged_event_count: usize,
}

impl CoalescedWinEventBatch {
    #[inline]
    pub const fn is_empty(&self) -> bool {
        !self.foreground && !self.minimize_start && !self.minimize_end
    }

    #[inline]
    pub const fn has_minimize_transition(&self) -> bool {
        self.minimize_start || self.minimize_end
    }
}

/// Pure single-frame (`< 16 ms`) trailing-edge coalescer merging rapid bursts of
/// `EVENT_SYSTEM_MINIMIZESTART`, `EVENT_SYSTEM_MINIMIZEEND`, and `EVENT_SYSTEM_FOREGROUND` into
/// one state evaluation and callback pass without dropping the final state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinEventFrameCoalescer {
    window_ms: u64,
    window_start_ms: Option<u64>,
    pending: CoalescedWinEventBatch,
}

impl Default for WinEventFrameCoalescer {
    fn default() -> Self {
        Self::new(u64::from(WINEVENT_FRAME_COALESCE_MS))
    }
}

impl WinEventFrameCoalescer {
    #[inline]
    pub const fn new(window_ms: u64) -> Self {
        Self {
            window_ms,
            window_start_ms: None,
            pending: CoalescedWinEventBatch {
                foreground: false,
                minimize_start: false,
                minimize_end: false,
                last_foreground_hwnd: 0,
                merged_event_count: 0,
            },
        }
    }

    #[inline]
    pub const fn window_ms(&self) -> u64 {
        self.window_ms
    }

    #[inline]
    pub const fn is_timer_armed(&self) -> bool {
        self.window_start_ms.is_some()
    }

    #[inline]
    pub const fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Records a focus/minimize WinEvent arriving at `now_ms`.
    /// Returns `true` on the first event of a new `< window_ms` frame (caller should arm its
    /// `window_ms` trailing timer), and `false` when merged into an already-armed frame window.
    pub fn record_event(&mut self, event: u32, hwnd: isize, now_ms: u64) -> bool {
        let bits = frame_event_bit(event);
        if bits == 0 {
            return false;
        }
        let fg_hwnd = if event == EVENT_SYSTEM_FOREGROUND {
            hwnd
        } else {
            0
        };
        self.record_bits(bits, fg_hwnd, now_ms)
    }

    pub(crate) fn record_bits(&mut self, bits: u32, fg_hwnd: isize, now_ms: u64) -> bool {
        if bits == 0 {
            return false;
        }
        if (bits & FRAME_BIT_FOREGROUND) != 0 {
            self.pending.foreground = true;
            if fg_hwnd != 0 {
                self.pending.last_foreground_hwnd = fg_hwnd;
            }
        }
        if (bits & FRAME_BIT_MINIMIZE_START) != 0 {
            self.pending.minimize_start = true;
        }
        if (bits & FRAME_BIT_MINIMIZE_END) != 0 {
            self.pending.minimize_end = true;
        }
        self.pending.merged_event_count = self.pending.merged_event_count.saturating_add(1);

        if self.window_start_ms.is_none() {
            self.window_start_ms = Some(now_ms);
            true
        } else {
            false
        }
    }

    /// Clock-driven flush: returns `Some(batch)` once `now_ms` has elapsed `>= window_ms` since the
    /// first event of the current batch, resetting the coalescer cleanly for subsequent frames.
    pub fn poll_flush(&mut self, now_ms: u64) -> Option<CoalescedWinEventBatch> {
        let start = self.window_start_ms?;
        if now_ms.saturating_sub(start) < self.window_ms {
            return None;
        }
        self.flush_now()
    }

    /// Immediately flushes the accumulated batch when the OS frame timer (`FRAME_COALESCE_TIMER_ID`)
    /// expires.
    pub fn flush_now(&mut self) -> Option<CoalescedWinEventBatch> {
        self.window_start_ms = None;
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }
}

/// Pure leading + trailing coalescing state machine for high-frequency window geometry
/// notifications (`EVENT_OBJECT_LOCATIONCHANGE`, `EVENT_SYSTEM_MOVESIZEEND`, minimize).
#[derive(Debug, Default)]
pub(in super::super) struct GeometryCoalescer {
    pub(super) timer_armed: bool,
    trailing_dirty: bool,
}

impl GeometryCoalescer {
    /// Records an incoming geometry event. Returns `true` on the leading edge when the caller
    /// should invoke `on_geometry_change` immediately and arm `GEOMETRY_TIMER_ID`.
    pub(in super::super) fn on_event(&mut self) -> bool {
        if !self.timer_armed {
            self.timer_armed = true;
            self.trailing_dirty = false;
            true
        } else {
            self.trailing_dirty = true;
            false
        }
    }

    /// Handles `GEOMETRY_TIMER_ID` expiry after `KillTimer`. Returns `true` when at least one
    /// event arrived while the timer was armed and a trailing callback is required.
    pub(in super::super) fn on_timer_elapsed(&mut self) -> bool {
        self.timer_armed = false;
        if self.trailing_dirty {
            self.trailing_dirty = false;
            true
        } else {
            false
        }
    }
}

/// Pure line-1 `WinEventProc` entry predicate rejecting `OBJID_CURSOR`, `OBJID_CARET`, child
/// control rearrangements (`id_child != CHILDID_SELF`), and null/invalid `HWND`s.
#[inline]
pub fn should_accept_winevent_entry(id_object: i32, id_child: i32, hwnd: HWND) -> bool {
    !(id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid())
}

#[inline]
pub(in super::super) fn should_ignore_win_event_window(
    is_visible: bool,
    is_iconic: bool,
    ex_style: u32,
    has_owner: bool,
    require_non_iconic: bool,
) -> bool {
    if !is_visible {
        return true;
    }
    if require_non_iconic && is_iconic {
        return true;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return true;
    }
    if has_owner && (ex_style & WS_EX_APPWINDOW.0) == 0 {
        return true;
    }
    false
}

/// Evaluates an incoming geometry rectangle for `target_raw` against `last_geometry_rects`.
/// Returns `(rect_changed, size_changed)`.
pub(in super::super) fn record_geometry_rect_change(
    last_rects: &mut HashMap<isize, (i32, i32, i32, i32)>,
    target_raw: isize,
    rect: (i32, i32, i32, i32),
) -> (bool, bool) {
    if let Some((_, &prev)) = last_rects.get_key_value(&target_raw) {
        if prev == rect {
            return (false, false);
        }
        let prev_w = prev.2 - prev.0;
        let prev_h = prev.3 - prev.1;
        let next_w = rect.2 - rect.0;
        let next_h = rect.3 - rect.1;
        last_rects.insert(target_raw, rect);
        (true, prev_w != next_w || prev_h != next_h)
    } else {
        if last_rects.len() >= 256 {
            last_rects.retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool());
        }
        last_rects.insert(target_raw, rect);
        (true, true)
    }
}

#[cfg(test)]
#[inline]
pub(in super::super) fn is_lifecycle_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_SYSTEM_FOREGROUND
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_CLOAKED
            | EVENT_OBJECT_UNCLOAKED
    )
}

#[cfg(test)]
#[inline]
pub(in super::super) fn is_geometry_win_event(event: u32) -> bool {
    matches!(
        event,
        EVENT_OBJECT_LOCATIONCHANGE
            | EVENT_SYSTEM_MOVESIZEEND
            | EVENT_SYSTEM_MINIMIZESTART
            | EVENT_SYSTEM_MINIMIZEEND
    )
}
