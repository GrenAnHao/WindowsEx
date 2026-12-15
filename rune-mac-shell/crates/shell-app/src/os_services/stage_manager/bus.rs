//! Four-thread lock-free communication bus (`T1` MouseHook, `T2` WinEvent, `T3` WGC, `T4` DComp).
//!
//! Zero locks on `T1` (`WH_MOUSE_LL`), `T2` (`WinEventProc`), and `T3` (WGC frame callback) hot paths:
//! - Seam barriers are published by `T4` into an `ArcSwap` snapshot read wait-free by `T1`.
//! - `T3` signals updated WGC capture slots via `AtomicU64` bitmask (`fetch_or(..., Release)`).
//! - Discrete events flow through bounded `crossbeam_channel` (`try_send`, never blocking OS hooks)
//!   and wake `T4`'s `MsgWaitForMultipleObjectsEx` loop via a Win32 auto-reset event handle.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, Sender, bounded};
use shell_ui::{Rect2D, SidebarEdge, StageManagerConfig};
use shell_win32::OwnedHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};

/// Physical-pixel seam speed-bump barrier zone checked wait-free on `T1` (`WH_MOUSE_LL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeamBarrierZone {
    pub mon_idx: usize,
    pub edge: SidebarEdge,
    /// Shared seam X coordinate in physical screen pixels (`left` or `right` edge of this monitor).
    pub seam_x_phys: i32,
    /// Trimmed seam Y range (`[work_rect.top + 8px, work_rect.bottom - 8px]`) excluding top/bottom corners.
    pub seam_top_phys: i32,
    pub seam_bottom_phys: i32,
    /// Monitor DPI scale (`dpi / 96.0`) scaling the `56.0 * dpi_scale` pressure pool threshold.
    pub dpi_scale_milli: u32,
}

/// Snapshot published by `T4` for wait-free hit/barrier reads inside `T1` (`WH_MOUSE_LL`).
#[derive(Clone, Debug, Default)]
pub struct SeamBarrierSnapshot {
    pub enabled: bool,
    pub is_rdp_session: bool,
    pub is_elevated_drag_exempt: bool,
    pub barriers: Vec<SeamBarrierZone>,
}

/// Discrete event delivered to `T4` without ever blocking `T1`, `T2`, or `T3`.
#[derive(Clone, Debug)]
pub enum BusEvent {
    WinShow(isize),
    WinHide(isize),
    WinDestroy(isize),
    WinCloaked(isize),
    WindowClosed(isize),
    ShellWindowDestroyed(isize),
    ProcessTerminated(u32),
    WinForeground(isize),
    WinMinimizeStart(isize),
    WinMoveSizeStart(isize),
    WinMoveSizeEnd(isize),
    ActiveWindowGeometryChanged(isize),
    SeamDwellTimeout { mon_idx: usize },
    DesktopWallpaperClick { mon_idx: usize, move_px: f32 },
    ExternalPointerDown { pt_phys: (i32, i32) },
    ExternalPointerClick { pt_phys: (i32, i32), target_hwnd: isize, move_px: f32 },
    OverlayHoverMove { monitor: String, cursor_dip: (f32, f32) },
    OverlayHoverMovePx { monitor: String, client_px: (i32, i32) },
    OverlayHoverLeave { monitor: String },
    SidebarWakeHoverEnter { monitor: String },
    SidebarScrollWheel { monitor: String, delta_steps: i32 },
    OverlayClick { monitor: String, cursor_dip: (f32, f32), shift_held: bool },
    OverlayClickPx { monitor: String, client_px: (i32, i32), shift_held: bool },
    OverlayRightClickPx { monitor: String, client_px: (i32, i32), shift_held: bool },
    OverlayDragOutMerge { monitor: String, slot_idx: usize, dist_dip: f32 },
    SidebarDragStart {
        monitor: String,
        slot_idx: usize,
        client_px: (i32, i32),
        screen_phys: (i32, i32),
    },
    SidebarDragMove { monitor: String, screen_phys: (i32, i32) },
    SidebarDragEnd { monitor: String, screen_phys: (i32, i32), cancelled: bool },
    OverlayRdpPillClick { monitor: String },
    IconTextureReady { app_key: String, rgba_mip0_128: Vec<u8> },
    DisplayTopologyChanged,
    HotkeyToggleStageManager,
    ConfigUpdated(StageManagerConfig),
    DockAppClick { monitor: String, app_key: String, alt_held: bool },
    DockStashActiveApp { monitor: String, app_key: String },
    OverlayYieldChanged {
        screenshot_yielded: bool,
        non_topmost_target_hwnd: Option<isize>,
        fullscreen_monitor_rects: Vec<(i32, i32, i32, i32)>,
    },
    ThemeOrMotionChanged,
    Shutdown,
}

/// Shared lock-free bus connecting `T1`, `T2`, `T3`, and `T4`.
pub struct LockFreeShellBus {
    seams: ArcSwap<SeamBarrierSnapshot>,
    wgc_dirty_bits: AtomicU64,
    stage_enabled: AtomicBool,
    wgc_drag_paused: AtomicBool,
    screenshot_yielded: AtomicBool,
    reduce_motion_override: AtomicBool,
    shutdown: AtomicBool,
    tx: Sender<BusEvent>,
    rx: Receiver<BusEvent>,
    wake_event: OwnedHandle,
}

// SAFETY: `OwnedHandle(HANDLE)` wraps a kernel auto-reset Event handle which is thread-safe
// for concurrent `SetEvent` / `MsgWaitForMultipleObjectsEx` across `T1..T4` and UI threads.
unsafe impl Send for LockFreeShellBus {}
unsafe impl Sync for LockFreeShellBus {}

impl LockFreeShellBus {
    /// Creates a new four-thread bus with a bounded non-blocking control channel (`2048` slots)
    /// and a Win32 auto-reset event handle for `MsgWaitForMultipleObjectsEx`.
    pub fn new() -> windows::core::Result<Arc<Self>> {
        // SAFETY: Valid default security attributes, auto-reset (`bManualReset = false`),
        // initially non-signaled, unnamed event object.
        let raw_ev = unsafe { CreateEventW(None, false, false, None)? };
        let wake_event = OwnedHandle(raw_ev);
        let (tx, rx) = bounded(2048);
        Ok(Arc::new(Self {
            seams: ArcSwap::from_pointee(SeamBarrierSnapshot::default()),
            wgc_dirty_bits: AtomicU64::new(0),
            stage_enabled: AtomicBool::new(false),
            wgc_drag_paused: AtomicBool::new(false),
            screenshot_yielded: AtomicBool::new(false),
            reduce_motion_override: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            tx,
            rx,
            wake_event,
        }))
    }

    /// Returns the raw Win32 `HANDLE` value for `T4` `MsgWaitForMultipleObjectsEx`.
    #[inline]
    pub fn wake_handle(&self) -> HANDLE {
        self.wake_event.0
    }

    /// Signals `T4` to wake up immediately. Safe to call from any thread (`T1`/`T2`/`T3`/UI).
    #[inline]
    pub fn signal_wake(&self) {
        // SAFETY: `wake_event` remains alive while any `Arc<LockFreeShellBus>` exists.
        unsafe {
            let _ = SetEvent(self.wake_event.0);
        }
    }

    /// Publishes an updated wait-free seam barrier snapshot from `T4` for `T1` readers.
    #[inline]
    pub fn publish_seams(&self, snapshot: SeamBarrierSnapshot) {
        self.seams.store(Arc::new(snapshot));
    }

    /// Loads the latest wait-free seam barrier snapshot on `T1` (`WH_MOUSE_LL`).
    #[inline]
    pub fn load_seams(&self) -> arc_swap::Guard<Arc<SeamBarrierSnapshot>> {
        self.seams.load()
    }

    /// Non-blocking enqueue from any producer thread (`T1`, `T2`, STA icon thread, UI, hotkey).
    #[inline]
    pub fn post(&self, ev: BusEvent) {
        let _ = self.tx.try_send(ev);
        self.signal_wake();
    }

    /// Marks WGC capture slot `slot_idx` (`0..64`) dirty without touching any mutex or D3D11 Context.
    /// No-ops immediately while `wgc_drag_paused` is active so external drags suffer 0 wakeups.
    #[inline]
    pub fn mark_wgc_slot_dirty(&self, slot_idx: u8) {
        if slot_idx < 64 && !self.wgc_drag_paused.load(Ordering::Acquire) {
            let prev = self.wgc_dirty_bits.fetch_or(1u64 << slot_idx, Ordering::Release);
            if prev == 0 {
                self.signal_wake();
            }
        }
    }

    /// Updates lock-free Stage Manager enable flag read by async `WM_INPUT` subscribers.
    #[inline]
    pub fn set_stage_enabled(&self, enabled: bool) {
        self.stage_enabled.store(enabled, Ordering::Release);
    }

    /// Returns `true` when Stage Manager is currently enabled.
    #[inline]
    pub fn is_stage_enabled(&self) -> bool {
        self.stage_enabled.load(Ordering::Acquire)
    }

    /// Pauses or resumes `T3 -> T4` WGC dirty wakeups during external window Drag-Freeze Mode.
    #[inline]
    pub fn set_wgc_drag_paused(&self, paused: bool) {
        self.wgc_drag_paused.store(paused, Ordering::Release);
        if paused {
            self.wgc_dirty_bits.store(0, Ordering::Release);
        }
    }

    /// Returns `true` while `T3` WGC dirty wakeups are suspended for an active window drag.
    #[inline]
    pub fn is_wgc_drag_paused(&self) -> bool {
        self.wgc_drag_paused.load(Ordering::Acquire)
    }

    /// Updates lock-free screenshot overlay yield state read wait-free by sidebar `wnd_proc`.
    #[inline]
    pub fn set_screenshot_yielded(&self, yielded: bool) {
        self.screenshot_yielded.store(yielded, Ordering::Release);
    }

    /// Returns `true` while Stage Manager overlays must yield Z-order and mouse hit-testing
    /// below an active fullscreen screenshot overlay.
    #[inline]
    pub fn is_screenshot_yielded(&self) -> bool {
        self.screenshot_yielded.load(Ordering::Acquire)
    }

    /// Updates lock-free shell `Reduce Motion` override read by `T4` spring/flight loops.
    #[inline]
    pub fn set_reduce_motion_override(&self, enabled: bool) {
        self.reduce_motion_override.store(enabled, Ordering::Release);
    }

    /// Returns `true` when shell Control Center `Reduce Motion` override is active.
    #[inline]
    pub fn is_reduce_motion_override(&self) -> bool {
        self.reduce_motion_override.load(Ordering::Acquire)
    }

    /// Atomically drains all pending dirty WGC slot bits on `T4`.
    #[inline]
    pub fn take_wgc_dirty_mask(&self) -> u64 {
        self.wgc_dirty_bits.swap(0, Ordering::AcqRel)
    }

    /// Non-blocking drain step on `T4` returning `Some(event)` while pending events remain.
    #[inline]
    pub fn try_pop_event(&self) -> Option<BusEvent> {
        self.rx.try_recv().ok()
    }

    /// Marks shutdown and wakes `T4` and worker loops.
    #[inline]
    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.tx.try_send(BusEvent::Shutdown);
        self.signal_wake();
    }

    /// Returns `true` once shutdown has been requested.
    #[inline]
    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
}

/// Converts a physical desktop `RECT` + scale into logical [`Rect2D`].
#[inline]
pub fn rect_phys_to_dip(left: i32, top: i32, right: i32, bottom: i32, dpi_scale: f32) -> Rect2D {
    let inv = 1.0 / dpi_scale.max(0.5);
    Rect2D {
        left: left as f32 * inv,
        top: top as f32 * inv,
        right: right as f32 * inv,
        bottom: bottom as f32 * inv,
    }
}
