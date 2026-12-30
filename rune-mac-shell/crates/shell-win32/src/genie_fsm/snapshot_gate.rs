use std::ffi::c_void;
use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use crate::genie_hook::{WindowBgraSnapshot, is_live_window};

use super::registry::{GenieRegistry, global_genie_registry};
use super::state_machine::{
    SC_RESTORE_PRINTWINDOW_LOCKOUT_MS, SNAPSHOT_DEAD_RATIO_PCT, SNAPSHOT_MIN_FRAME_PX,
    SNAPSHOT_PROBE_GRID, SNAPSHOT_STUB_EXCLUDE_H_PX, SNAPSHOT_STUB_EXCLUDE_W_PX,
};

/// Verdict of the snapshot integrity gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotVerdict {
    Accept,
    /// Gate 1: IsIconic(hwnd) is true.
    RejectIconic,
    /// Gate 1: DWMWA_EXTENDED_FRAME_BOUNDS width or height <= SNAPSHOT_MIN_FRAME_PX (160x28 stub).
    RejectStubSize,
    /// Gate 2: SC_RESTORE posted < SC_RESTORE_PRINTWINDOW_LOCKOUT_MS ago and hold not complete.
    RejectRestoreLockout,
    /// Gate 3 precondition: buffer length does not match width x height x 4.
    RejectMalformed,
    /// Gate 3: >= 92 % of body samples are pure black (opaque) or fully transparent.
    RejectDeadPixels,
}

impl SnapshotVerdict {
    #[inline]
    pub const fn is_valid(self) -> bool {
        matches!(self, Self::Accept)
    }
}

/// Live facts probed once per gate evaluation (pure so the gate is unit-testable).
#[derive(Debug, Clone, Copy)]
pub struct WindowSnapshotProbe {
    pub is_iconic: bool,
    pub frame_w_px: i32,
    pub frame_h_px: i32,
    pub sc_restore_sent_at: Option<Instant>,
    pub hold_complete: bool,
}

impl WindowSnapshotProbe {
    /// Probe of a healthy, fully-restored window with no recent SC_RESTORE.
    pub fn healthy(frame_w_px: i32, frame_h_px: i32) -> Self {
        Self {
            is_iconic: false,
            frame_w_px,
            frame_h_px,
            sc_restore_sent_at: None,
            hold_complete: true,
        }
    }
}

#[inline]
fn is_dead_pixel(bgra: &[u8]) -> bool {
    // Pure black (R < 3, G < 3, B < 3, A > 0) or fully transparent (A == 0).
    let [b, g, r, a] = [bgra[0], bgra[1], bgra[2], bgra[3]];
    a == 0 || (r < 3 && g < 3 && b < 3)
}

/// Counts (dead, total) samples on a SNAPSHOT_PROBE_GRID x SNAPSHOT_PROBE_GRID lattice over the
/// image, skipping samples inside the top-left stub exclusion rectangle. physical_w_px is the
/// window's physical width the image was captured from (<= 1:1 when downscaled to 1280 px).
pub fn window_snapshot_dead_sample_counts(
    width: u32,
    height: u32,
    physical_w_px: i32,
    bgra: &[u8],
) -> (u64, u64) {
    if width == 0 || height == 0 || bgra.len() != width as usize * height as usize * 4 {
        return (1, 1);
    }
    let scale = if physical_w_px > 0 {
        (width as f64 / physical_w_px as f64).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let excl_w = SNAPSHOT_STUB_EXCLUDE_W_PX as f64 * scale;
    let excl_h = SNAPSHOT_STUB_EXCLUDE_H_PX as f64 * scale;
    let grid = SNAPSHOT_PROBE_GRID;
    let mut dead = 0u64;
    let mut total = 0u64;
    for gy in 0..grid {
        let y = (((gy as f64 + 0.5) * height as f64) / grid as f64).floor() as u32;
        for gx in 0..grid {
            let x = (((gx as f64 + 0.5) * width as f64) / grid as f64).floor() as u32;
            if (x as f64) < excl_w && (y as f64) < excl_h {
                continue;
            }
            let idx = (y as usize * width as usize + x as usize) * 4;
            total += 1;
            if is_dead_pixel(&bgra[idx..idx + 4]) {
                dead += 1;
            }
        }
    }
    if total == 0 {
        (1, 1)
    } else {
        (dead, total)
    }
}

/// Gate 3: true when >= SNAPSHOT_DEAD_RATIO_PCT % of body samples are dead.
pub fn window_snapshot_body_is_dead(
    width: u32,
    height: u32,
    physical_w_px: i32,
    bgra: &[u8],
) -> bool {
    let (dead, total) = window_snapshot_dead_sample_counts(width, height, physical_w_px, bgra);
    dead * 100 >= total * SNAPSHOT_DEAD_RATIO_PCT
}

/// Validates a snapshot captured **before** a window minimized (used for hook-originated
/// minimizes whose `EVENT_SYSTEM_MINIMIZESTART` arrives after `IsIconic(hwnd)` flips to `true`).
/// Checks only the snapshot's own dimensions, buffer integrity, and non-dead body pixels without
/// probing live `IsIconic` / `160x28` iconic stub bounds.
pub fn evaluate_pre_minimize_snapshot(snapshot: &WindowBgraSnapshot) -> SnapshotVerdict {
    if snapshot.w_px <= SNAPSHOT_MIN_FRAME_PX || snapshot.h_px <= SNAPSHOT_MIN_FRAME_PX {
        return SnapshotVerdict::RejectStubSize;
    }
    if snapshot.width == 0
        || snapshot.height == 0
        || snapshot.bgra.len() != snapshot.width as usize * snapshot.height as usize * 4
    {
        return SnapshotVerdict::RejectMalformed;
    }
    if window_snapshot_body_is_dead(
        snapshot.width,
        snapshot.height,
        snapshot.w_px,
        &snapshot.bgra,
    ) {
        return SnapshotVerdict::RejectDeadPixels;
    }
    SnapshotVerdict::Accept
}

/// Pure four-fold gate over a probed window and a candidate snapshot.
pub fn evaluate_window_snapshot(
    probe: &WindowSnapshotProbe,
    snapshot: &WindowBgraSnapshot,
    now: Instant,
) -> SnapshotVerdict {
    // Gate 1: window must be non-iconic with a real-sized extended frame (not the 160x28 stub).
    if probe.is_iconic {
        return SnapshotVerdict::RejectIconic;
    }
    if probe.frame_w_px <= SNAPSHOT_MIN_FRAME_PX
        || probe.frame_h_px <= SNAPSHOT_MIN_FRAME_PX
        || snapshot.w_px <= SNAPSHOT_MIN_FRAME_PX
        || snapshot.h_px <= SNAPSHOT_MIN_FRAME_PX
    {
        return SnapshotVerdict::RejectStubSize;
    }
    // Gate 2: never let a sync capture race the post-SC_RESTORE repaint gap.
    if let Some(sent_at) = probe.sc_restore_sent_at
        && !probe.hold_complete
        && now.saturating_duration_since(sent_at)
            < Duration::from_millis(SC_RESTORE_PRINTWINDOW_LOCKOUT_MS)
    {
        return SnapshotVerdict::RejectRestoreLockout;
    }
    // Gate 3: dead (black / transparent) body = transition black frame or minimized stub.
    if snapshot.width == 0
        || snapshot.height == 0
        || snapshot.bgra.len() != snapshot.width as usize * snapshot.height as usize * 4
    {
        return SnapshotVerdict::RejectMalformed;
    }
    if window_snapshot_body_is_dead(
        snapshot.width,
        snapshot.height,
        snapshot.w_px,
        &snapshot.bgra,
    ) {
        return SnapshotVerdict::RejectDeadPixels;
    }
    SnapshotVerdict::Accept
}

/// Probes live Win32 facts (IsIconic, DWMWA_EXTENDED_FRAME_BOUNDS) and the FSM lockout state.
pub fn probe_window_for_snapshot(hwnd: isize, registry: &GenieRegistry) -> WindowSnapshotProbe {
    let (sc_restore_sent_at, mut hold_complete) =
        registry.with(hwnd, |f| f.snapshot_lockout());
    let (is_iconic, frame_w_px, frame_h_px) = if hwnd == 0 || !is_live_window(hwnd) {
        (true, 0, 0)
    } else {
        let h = HWND(hwnd as *mut c_void);
        let iconic = unsafe { IsIconic(h) }.as_bool();
        let mut rc = RECT::default();
        let ok = unsafe {
            DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rc as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if ok {
            (iconic, rc.right - rc.left, rc.bottom - rc.top)
        } else {
            (iconic, 0, 0)
        }
    };
    if is_iconic {
        // An iconic window has by definition not completed any hold.
        hold_complete = false;
    }
    WindowSnapshotProbe {
        is_iconic,
        frame_w_px,
        frame_h_px,
        sc_restore_sent_at,
        hold_complete,
    }
}

/// Four-fold snapshot gate against an explicit registry.
pub fn is_valid_window_snapshot_with(
    registry: &GenieRegistry,
    hwnd: isize,
    snapshot: &WindowBgraSnapshot,
) -> SnapshotVerdict {
    let now = Instant::now();
    evaluate_window_snapshot(&probe_window_for_snapshot(hwnd, registry), snapshot, now)
}

/// Four-fold snapshot gate against the process-wide registry (IsIconic, extended frame size,
/// SC_RESTORE lockout, dead-body pixel probe). Only Accept may overwrite last_valid_snapshot.
pub fn is_valid_window_snapshot(hwnd: isize, snapshot: &WindowBgraSnapshot) -> bool {
    is_valid_window_snapshot_with(global_genie_registry(), hwnd, snapshot).is_valid()
}
