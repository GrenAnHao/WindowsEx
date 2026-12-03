//! Background GPU Genie animator actor orchestrating lazy `GpuGenieOverlay` lifetime,
//! `GenieSnapshotCache` lookups/pre-captures, dual-path WGC live-texture streaming (`Path A`
//! cloaked live capture vs `Path B` zero-flash overlap hold), and reversible `MinAnimateSuppressor`
//! / `LayeredRestoreToken` safety guards.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_compositor::{
    GenieAnimationCallbacks, GenieHandoffStrategy, GenieLook, GenieRect, GenieSessionController,
    GenieSessionFrame, GenieSessionStep, GpuGenieOverlay, HandoffHoldConfig, HandoffHoldFsm,
    HandoffPhase, LiveTextureUpdate,
};
use shell_win32::{
    ComGuard, GENIE_SETTLE_EPS_U, GenieCloakPath, GenieHandoffPlanner, GeniePhase, GenieRegistry,
    GenieTarget, GenieWin32Command, GenieSnapshotCache, LayeredRestoreToken, MinAnimateSuppressor,
    Win32WindowActionOps, WindowActionOps, WindowBgraSnapshot, capture_window_bgra,
    focus_specific_hwnd, global_genie_registry, is_live_window, is_valid_window_snapshot_with,
    is_window_minimized, minimize_foreground_app_windows,
    minimize_window, order_minimize_hwnds_secondary_first, restore_minimized_window_atomic,
    restore_or_reopen_hwnd, try_cloak_via_layered_alpha, window_snapshot_body_is_dead,
};
#[cfg(test)]
use shell_compositor::HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

use crate::os_services::live_window_capture::{
    AcquiredWgcFrame, LiveWindowCapture, capture_single_bgra_frame_with_device,
    check_frame_has_visible_content,
};

const PRE_CAPTURE_THROTTLE: Duration = Duration::from_millis(2500);
const PRE_CAPTURE_MOVE_THROTTLE: Duration = Duration::from_millis(1500);
const SELF_MINIMIZE_SUPPRESS_WINDOW: Duration = Duration::from_millis(1200);
const PRE_CAPTURE_PRUNE_LIMIT: usize = 128;
/// Maximum time Path B minimize (or cold Path A fallback) waits for a single fresh WGC BGRA frame.
const PATH_B_MINIMIZE_CAPTURE_TIMEOUT: Duration = Duration::from_millis(80);
/// Maximum time Path A minimize polls `IsIconic(hwnd)` after posting `SC_MINIMIZE` before restoring
/// `LayeredRestoreToken` so a hung app never stalls the Genie actor indefinitely.
const MINIMIZE_SETTLE_TIMEOUT: Duration = Duration::from_millis(150);
/// Polling interval while waiting for `IsIconic(hwnd)` during Path A minimize handoff.
const MINIMIZE_SETTLE_POLL: Duration = Duration::from_millis(5);
/// Idle timeout after the last Genie animation before releasing the dedicated D3D11
/// `GpuGenieOverlay` device (reclaims ~915 NT handles, 32 driver worker threads on 32-core AMD
/// GPUs, and ~35–55 MB private RAM while idle with zero background wakeups once dropped).
const GENIE_OVERLAY_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Backoff after a failed `GpuGenieOverlay::new()` attempt so repeated animations never tight-loop
/// device creation while still allowing recovery after transient GPU/driver resets.
const GENIE_OVERLAY_RETRY_BACKOFF: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Pure, Testable Dual-Path Routing & Restore Orchestration
// ---------------------------------------------------------------------------

// Per-direction routing types kept for the deterministic dual-path unit tests below; the
// unified reversible session selects its cloak path once per session (see run_genie_session).
/// Dual-path minimize route decided purely from the layered-alpha cloak probe.
#[cfg(test)]
#[derive(Debug)]
enum GenieMinimizePath<T> {
    /// Path A (Normal windows): cloaked at `LWA_ALPHA = 1` while staying live for 60/120fps WGC
    /// streaming; `SC_MINIMIZE` fires at the u = 1 convergence under `MinAnimateSuppressor`.
    PathALiveCloaked { cloak_token: T },
    /// Path B (UIPI elevated admin windows & `UpdateLayeredWindow` windows like WeChat):
    /// captures a fresh frame and minimizes immediately after Frame 0.
    PathBImmediate,
}

#[cfg(test)]
impl<T> GenieMinimizePath<T> {
    #[inline]
    fn from_cloak(cloak_token: Option<T>) -> Self {
        match cloak_token {
            Some(token) => Self::PathALiveCloaked { cloak_token: token },
            None => Self::PathBImmediate,
        }
    }

    #[inline]
    fn strategy(&self) -> GenieHandoffStrategy {
        match self {
            Self::PathALiveCloaked { .. } => GenieHandoffStrategy::PathAMinimizeAtEnd,
            Self::PathBImmediate => GenieHandoffStrategy::PathBMinimizeImmediate,
        }
    }
}

/// Dual-path restore route decided purely from the layered-alpha cloak probe.
#[cfg(test)]
#[derive(Debug)]
enum GenieRestorePlan<T> {
    /// Path A (Normal windows): cloaked while `IsIconic`, restored after Frame 0, live WGC
    /// hot-swapped mid-flight, uncloaked + focused at the u = 0 convergence.
    PathALiveCloaked { cloak_token: T },
    /// Path B (UIPI elevated admin windows & `UpdateLayeredWindow` windows): keeps Genie overlay
    /// at full `opacity == 1.0` covering target rect at the u = 0 convergence, triggers
    /// `SC_RESTORE` inside [`HandoffHoldFsm`], waits for live WGC frame / `DwmFlush` / cap,
    /// then dissolves `1.0 -> 0.0`.
    PathBOverlapHold { hold_config: HandoffHoldConfig },
}

#[cfg(test)]
impl<T> GenieRestorePlan<T> {
    #[inline]
    fn from_cloak(cloak_token: Option<T>, hold_config: HandoffHoldConfig) -> Self {
        match cloak_token {
            Some(token) => Self::PathALiveCloaked { cloak_token: token },
            None => Self::PathBOverlapHold { hold_config },
        }
    }

    #[inline]
    fn strategy(&self) -> GenieHandoffStrategy {
        match self {
            Self::PathALiveCloaked { .. } => GenieHandoffStrategy::PathARestoreCloaked,
            Self::PathBOverlapHold { hold_config } => {
                GenieHandoffStrategy::PathBRestoreOverlapHold(*hold_config)
            }
        }
    }
}

/// Unified restore routing & Path B [`HandoffHoldFsm`] driver shared by deterministic
/// mock-ops unit tests.
#[cfg(test)]
#[derive(Debug)]
struct GenieRestoreDriver<T> {
    plan: GenieRestorePlan<T>,
    hold_fsm: Option<HandoffHoldFsm>,
    restore_triggered: bool,
}

#[cfg(test)]
impl<T> GenieRestoreDriver<T> {
    fn new(plan: GenieRestorePlan<T>) -> Self {
        let hold_fsm = match &plan {
            GenieRestorePlan::PathALiveCloaked { .. } => None,
            GenieRestorePlan::PathBOverlapHold { hold_config } => {
                Some(HandoffHoldFsm::new(*hold_config))
            }
        };
        Self {
            plan,
            hold_fsm,
            restore_triggered: false,
        }
    }

    #[inline]
    fn strategy(&self) -> GenieHandoffStrategy {
        self.plan.strategy()
    }

    #[inline]
    fn into_plan(self) -> GenieRestorePlan<T> {
        let _ = (&self.hold_fsm, self.restore_triggered);
        self.plan
    }

    #[inline]
    fn is_path_b(&self) -> bool {
        matches!(self.plan, GenieRestorePlan::PathBOverlapHold { .. })
    }

    /// Invoked at the u = 0 convergence when Path B fires `SC_RESTORE` underneath the full-cover
    /// Genie overlay, entering [`shell_compositor::HandoffPhase::Holding`] with `opacity == 1.0`.
    fn on_t1_restore_triggered(&mut self) {
        self.restore_triggered = true;
        if let Some(fsm) = self.hold_fsm.as_mut() {
            fsm.begin_hold();
        }
    }

    #[inline]
    fn hold_fsm_mut(&mut self) -> Option<&mut HandoffHoldFsm> {
        self.hold_fsm.as_mut()
    }
}

/// Pure predicate determining whether a minimize request may enter Path A (cloaked live WGC)
/// and whether Path B may spend up to `80 ms` capturing a fresh single-frame WGC snapshot.
///
/// Hook-originated minimizes (`!is_explicit`, e.g. titlebar `_` button / `Win+Down`) and already-
/// minimized windows (`already_minimized`) MUST route directly to Path B without cloaking or
/// stalling on fresh WGC capture, since the OS is already minimizing the window.
#[inline]
const fn minimize_route_allows_live_wgc(is_explicit: bool, already_minimized: bool) -> bool {
    is_explicit && !already_minimized
}

#[cfg(test)]
fn plan_minimize_with_ledger<O: shell_win32::LayeredWindowOps + Send + Sync + 'static>(
    ledger: &Arc<shell_win32::LayeredCloakLedger<O>>,
    hwnd: isize,
    is_explicit: bool,
    already_minimized: bool,
) -> GenieMinimizePath<shell_win32::LayeredRestoreGuard<O>> {
    if !minimize_route_allows_live_wgc(is_explicit, already_minimized) {
        return GenieMinimizePath::PathBImmediate;
    }
    GenieMinimizePath::from_cloak(shell_win32::try_cloak_via_layered_alpha_with_ops(
        ledger, hwnd,
    ))
}

#[cfg(test)]
fn plan_restore_with_ledger<O: shell_win32::LayeredWindowOps + Send + Sync + 'static>(
    ledger: &Arc<shell_win32::LayeredCloakLedger<O>>,
    hwnd: isize,
    hold_config: HandoffHoldConfig,
) -> GenieRestorePlan<shell_win32::LayeredRestoreGuard<O>> {
    GenieRestorePlan::from_cloak(
        shell_win32::try_cloak_via_layered_alpha_with_ops(ledger, hwnd),
        hold_config,
    )
}

// ---------------------------------------------------------------------------
// RAII Live WGC Frame Lease, Iconic Stub Guard & Capture Slot
// ---------------------------------------------------------------------------

/// Disposition of a polled WGC frame with respect to Windows' `IsIconic` (`160x28` titlebar stub)
/// state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconicFrameDisposition {
    /// Target window is currently minimized (`IsIconic`): drain & drop any queued WGC frame so the
    /// 2-buffer pool never stalls, yet strictly reject it from hot-swapping or ending hold.
    DrainAndRejectIconic,
    /// Target window is non-iconic: safe to inspect and consume live WGC frames.
    AcceptLive,
}

#[inline]
const fn evaluate_iconic_frame_guard(is_iconic: bool) -> IconicFrameDisposition {
    if is_iconic {
        IconicFrameDisposition::DrainAndRejectIconic
    } else {
        IconicFrameDisposition::AcceptLive
    }
}

/// Pure Path A live-frame polling helper shared by [`LiveCaptureSlot::poll_live_update`] and
/// deterministic unit tests.
///
/// Always drains any queued frame (even when `is_iconic == true`) so WGC's 2-buffer pool never
/// stalls, rejects iconic `160x28` stub frames without latching `first_visible_latched`, and once
/// non-iconic verifies `check_visible` strictly until the first visible frame latches.
fn poll_live_frame_with_iconic_guard<F, T>(
    is_iconic: bool,
    require_first_visible_check: bool,
    first_visible_latched: &mut bool,
    drain_frame: impl FnOnce() -> Option<F>,
    check_visible: impl FnOnce(&F) -> bool,
    into_update: impl FnOnce(F) -> Option<T>,
) -> Option<T> {
    let frame = drain_frame()?;
    if evaluate_iconic_frame_guard(is_iconic) == IconicFrameDisposition::DrainAndRejectIconic {
        drop(frame);
        return None;
    }
    if require_first_visible_check && !*first_visible_latched {
        if !check_visible(&frame) {
            drop(frame);
            return None;
        }
        *first_visible_latched = true;
    }
    into_update(frame)
}

/// Verdict of a Path B `HandoffHold` readiness probe on the newest WGC frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandoffFrameVerdict {
    /// The frame pool was empty on this tick.
    NoFrame,
    /// Target is still `IsIconic`: the frame is drained (so WGC's 2-buffer pool never stalls)
    /// but rejected — a minimized `160x28` titlebar stub never proves the real window painted.
    IconicStub,
    /// `frame_seq <= pre_restore_frame_seq`: a **historical** frame that was already parked in
    /// the WGC frame pool before `SC_RESTORE` (pre-minimize content / iconic stub). Drained and
    /// rejected — it must never be mistaken for "the real window has painted".
    HistoricalFrame,
    /// A brand-new frame (`frame_seq > pre_restore_frame_seq`) whose content is still blank /
    /// transparent: the restored GPU swap chain has not presented yet (elevated GPUI / Chromium /
    /// WPF leaving `IsIconic` on Win11 at `150%` DPI).
    BlankFreshFrame,
    /// A brand-new frame with visible content: the real window has painted underneath.
    FreshVisible,
}

impl HandoffFrameVerdict {
    #[inline]
    const fn is_ready(self) -> bool {
        matches!(self, Self::FreshVisible)
    }
}

/// Pure Path B `HandoffHold` readiness probe shared by
/// [`LiveCaptureSlot::poll_visible_ready`] and deterministic unit tests.
///
/// Always drains any queued frame so WGC's 2-buffer pool never stalls, and returns
/// [`HandoffFrameVerdict::FreshVisible`] **only** when the target is non-iconic AND the frame is
/// brand-new (`frame_seq > pre_restore_frame_seq`) AND it carries visible content.
fn poll_fresh_visible_frame_verdict<F>(
    is_iconic: bool,
    pre_restore_frame_seq: u64,
    drain_frame: impl FnOnce() -> Option<F>,
    frame_seq: impl FnOnce(&F) -> u64,
    check_visible: impl FnOnce(&F) -> bool,
) -> HandoffFrameVerdict {
    let Some(frame) = drain_frame() else {
        return HandoffFrameVerdict::NoFrame;
    };
    if evaluate_iconic_frame_guard(is_iconic) == IconicFrameDisposition::DrainAndRejectIconic {
        drop(frame);
        return HandoffFrameVerdict::IconicStub;
    }
    if frame_seq(&frame) <= pre_restore_frame_seq {
        drop(frame);
        return HandoffFrameVerdict::HistoricalFrame;
    }
    if !check_visible(&frame) {
        drop(frame);
        return HandoffFrameVerdict::BlankFreshFrame;
    }
    drop(frame);
    HandoffFrameVerdict::FreshVisible
}

/// Pure Path B live-update poll: identical verdict rules to
/// [`poll_fresh_visible_frame_verdict`], but every non-iconic frame is handed to `lease`
/// (instead of being dropped) so the Genie sheet can display it live. Readiness still requires
/// `FreshVisible`; the staging readback runs only for brand-new frames.
fn poll_fresh_visible_frame_lease<F, T>(
    is_iconic: bool,
    pre_restore_frame_seq: u64,
    drain_frame: impl FnOnce() -> Option<F>,
    frame_seq: impl FnOnce(&F) -> u64,
    check_visible: impl FnOnce(&F) -> bool,
    lease: impl FnOnce(F) -> Option<T>,
) -> (Option<T>, HandoffFrameVerdict) {
    let Some(frame) = drain_frame() else {
        return (None, HandoffFrameVerdict::NoFrame);
    };
    if evaluate_iconic_frame_guard(is_iconic) == IconicFrameDisposition::DrainAndRejectIconic {
        drop(frame);
        return (None, HandoffFrameVerdict::IconicStub);
    }
    let fresh = frame_seq(&frame) > pre_restore_frame_seq;
    let visible = fresh && check_visible(&frame);
    let verdict = if !fresh {
        HandoffFrameVerdict::HistoricalFrame
    } else if !visible {
        HandoffFrameVerdict::BlankFreshFrame
    } else {
        HandoffFrameVerdict::FreshVisible
    };
    (lease(frame), verdict)
}

/// Starts the Path B WGC probe on this tick (strictly once per slot, and only once `hwnd` is
/// non-iconic so WGC never binds to a minimized window). Failures are logged and leave the
/// `HandoffHold` on its `max_hold_ms` fallback residence.
fn ensure_path_b_wgc_probe(capture_slot: &RefCell<LiveCaptureSlot>, hwnd: isize, dev: &ID3D11Device) {
    let should_start = capture_slot
        .borrow_mut()
        .should_start_lazy_capture(is_window_minimized(hwnd));
    if !should_start {
        return;
    }
    match LiveWindowCapture::start(hwnd, Some(dev)) {
        Ok(cap) => capture_slot.borrow_mut().set_capture(cap),
        Err(err) => {
            eprintln!(
                "[shell-app] Genie Path B restore WGC probe unavailable for 0x{hwnd:X}: {err}"
            );
        }
    }
}

/// Owns an optional active [`LiveWindowCapture`] and the most recently leased [`AcquiredWgcFrame`].
///
/// Keeping `last_frame` alive across `GpuGenieOverlay::update_texture_from_d3d11` prevents WGC from
/// recycling the underlying `ID3D11Texture2D` before `CopySubresourceRegion` runs, while dropping
/// `last_frame` at the start of the next poll (and strictly before `capture.close()`) guarantees
/// WGC's 2-buffer pool never stalls or leaks.
#[derive(Default)]
struct LiveCaptureSlot {
    last_frame: Option<AcquiredWgcFrame>,
    capture: Option<LiveWindowCapture>,
    first_visible_latched: bool,
    start_attempted: bool,
    /// Verdict latch of the frame drained by the latest
    /// [`LiveCaptureSlot::poll_live_update_for_handoff`] (`true` only for `FreshVisible`);
    /// consumed by [`LiveCaptureSlot::take_handoff_ready`] on the same hold tick.
    last_handoff_ready: bool,
}

impl LiveCaptureSlot {
    fn set_capture(&mut self, capture: LiveWindowCapture) {
        self.close();
        self.capture = Some(capture);
        self.first_visible_latched = false;
        self.start_attempted = true;
    }

    /// Pure latch deciding whether the caller should invoke `LiveWindowCapture::start` on this
    /// tick (strictly once, and ONLY once `!is_iconic` so WGC never binds to a minimized window).
    fn should_start_lazy_capture(&mut self, is_iconic: bool) -> bool {
        if self.capture.is_some() || self.start_attempted || is_iconic {
            return false;
        }
        self.start_attempted = true;
        true
    }

    /// Releases the previous frame back to WGC's pool and pulls the newest available GPU texture.
    ///
    /// Guards against minimized `160x28` iconic stub frames (`is_window_minimized(hwnd)`) while
    /// still draining the mailbox so WGC's 2-buffer pool never stalls. When
    /// `require_first_visible_check` is `true` (Path A Restore), runs
    /// [`check_frame_has_visible_content`] until the first non-empty frame is latched so the
    /// cached snapshot stays visible while the newly unminimized window paints its first pixels;
    /// every subsequent frame streams lock-free with zero staging overhead.
    fn poll_live_update(
        &mut self,
        hwnd: isize,
        require_first_visible_check: bool,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate> {
        self.last_frame = None;
        let capture = self.capture.as_ref()?;
        let iconic = is_window_minimized(hwnd);
        let mut leased_frame = None;
        let update = poll_live_frame_with_iconic_guard(
            iconic,
            require_first_visible_check,
            &mut self.first_visible_latched,
            || capture.take_latest_frame(),
            |frame| {
                frame.texture().ok().is_some_and(|tex| {
                    let (w, h) = frame.content_size();
                    check_frame_has_visible_content(device, ctx, &tex, w, h)
                })
            },
            |frame| {
                let texture = frame.texture().ok()?;
                let crop = frame.visible_crop_for_hwnd(hwnd);
                leased_frame = Some(frame);
                Some(LiveTextureUpdate { texture, crop })
            },
        );
        self.last_frame = leased_frame;
        update
    }

    /// Probes whether the newest WGC frame is a **brand-new** (`seq > pre_restore_frame_seq`)
    /// frame with visible non-empty content (Path B Restore hold). Always drains the mailbox;
    /// rejects iconic `160x28` stubs, historical pre-restore pool frames and blank fresh frames
    /// so none of them can prematurely end `HandoffHold`.
    fn poll_visible_ready(
        &mut self,
        hwnd: isize,
        pre_restore_frame_seq: u64,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> bool {
        self.last_frame = None;
        let Some(capture) = self.capture.as_ref() else {
            return false;
        };
        let iconic = is_window_minimized(hwnd);
        poll_fresh_visible_frame_verdict(
            iconic,
            pre_restore_frame_seq,
            || capture.take_latest_frame(),
            AcquiredWgcFrame::seq,
            |frame| {
                frame.texture().ok().is_some_and(|tex| {
                    let (w, h) = frame.content_size();
                    check_frame_has_visible_content(device, ctx, &tex, w, h)
                })
            },
        )
        .is_ready()
    }

    /// Path B hold tick: drains the newest WGC frame (always, so the pool never stalls), leases it
    /// as the live texture update whenever the target is non-iconic, and latches the readiness
    /// verdict of **that same frame** (never a second drain) for the subsequent
    /// `poll_handoff_ready` call. The Genie sheet therefore shows the real, live window content
    /// (CPU numbers ticking) composited over the opaque underlay while the cover is held.
    fn poll_live_update_for_handoff(
        &mut self,
        hwnd: isize,
        pre_restore_frame_seq: u64,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate> {
        self.last_frame = None;
        self.last_handoff_ready = false;
        let capture = self.capture.as_ref()?;
        let iconic = is_window_minimized(hwnd);
        let mut leased_frame = None;
        let (update, verdict) = poll_fresh_visible_frame_lease(
            iconic,
            pre_restore_frame_seq,
            || capture.take_latest_frame(),
            AcquiredWgcFrame::seq,
            |frame| {
                frame.texture().ok().is_some_and(|tex| {
                    let (w, h) = frame.content_size();
                    check_frame_has_visible_content(device, ctx, &tex, w, h)
                })
            },
            |frame| {
                let texture = frame.texture().ok()?;
                let crop = frame.visible_crop_for_hwnd(hwnd);
                leased_frame = Some(frame);
                Some(LiveTextureUpdate { texture, crop })
            },
        );
        self.last_frame = leased_frame;
        self.last_handoff_ready = verdict.is_ready();
        update
    }

    /// Returns (and clears) the readiness verdict latched by the latest
    /// [`LiveCaptureSlot::poll_live_update_for_handoff`] on this very tick.
    fn take_handoff_ready(&mut self) -> bool {
        std::mem::take(&mut self.last_handoff_ready)
    }

    fn close(&mut self) {
        self.last_frame = None;
        self.first_visible_latched = false;
        self.start_attempted = false;
        self.last_handoff_ready = false;
        if let Some(mut cap) = self.capture.take() {
            cap.close();
        }
    }
}

impl Drop for LiveCaptureSlot {
    fn drop(&mut self) {
        self.close();
    }
}

// ---------------------------------------------------------------------------
// Actor Commands & Client Handle
// ---------------------------------------------------------------------------

enum GenieActorCmd {
    PreCapture {
        hwnd: isize,
        force: bool,
    },
    CachePreCapture {
        hwnd: isize,
        snapshot: WindowBgraSnapshot,
    },
    Minimize {
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
        snapshot: Option<WindowBgraSnapshot>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
        is_explicit: bool,
    },
    Restore {
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    },
    UnhideAndFocus {
        focus_hwnd: isize,
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    },
    PruneDeadWindows,
    Shutdown,
}

/// Non-blocking cloneable client handle for queueing GPU Genie minimize/restore/unhide transitions
/// and background RAM snapshot pre-captures.
#[derive(Clone)]
pub struct GenieActorClient {
    tx: SyncSender<GenieActorCmd>,
    preview_cache: Arc<Mutex<GenieSnapshotCache>>,
    animations_disabled: Arc<AtomicBool>,
}

impl GenieActorClient {
    /// Returns `true` when window minimize/restore animations are disabled (via Shell config,
    /// `Reduce Motion`, or OS `iMinAnimate == 0`), instructing callers to take the 100% physical
    /// bypass path (zero Genie overlay, zero thumbnail capture, zero `WS_EX_LAYERED` cloak).
    #[inline]
    pub fn are_animations_disabled(&self) -> bool {
        self.animations_disabled.load(Ordering::Acquire)
    }

    /// Read-only, non-evicting lookup of a cached pre-minimize BGRA snapshot for `hwnd` (used by
    /// the Window Fan background thumbnail worker to preview minimized windows without touching
    /// the active Genie animation queue).
    pub fn load_preview_snapshot(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        if hwnd == 0 {
            return None;
        }
        let cache = self
            .preview_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.load_preview(hwnd)
    }

    /// Queues a throttled non-blocking RAM pre-capture for visible window `hwnd`.
    pub fn pre_capture(&self, hwnd: isize) {
        if hwnd == 0 || self.are_animations_disabled() {
            return;
        }
        let _ = self
            .tx
            .try_send(GenieActorCmd::PreCapture { hwnd, force: false });
    }

    /// Refreshes the RAM pre-capture for `hwnd` after a window move/resize (`350ms` coalesce).
    pub fn pre_capture_moved(&self, hwnd: isize) {
        if hwnd == 0 || self.are_animations_disabled() {
            return;
        }
        let _ = self
            .tx
            .try_send(GenieActorCmd::PreCapture { hwnd, force: true });
    }

    /// Stores a caller-captured RAM pre-capture directly in the actor cache (used right before
    /// synchronously hiding windows so `PrintWindow` never races with `SW_HIDE`).
    pub fn cache_pre_capture(&self, hwnd: isize, snapshot: WindowBgraSnapshot) {
        if hwnd == 0 || self.are_animations_disabled() {
            return;
        }
        let _ = self
            .tx
            .try_send(GenieActorCmd::CachePreCapture { hwnd, snapshot });
    }

    /// Queues a non-blocking pass to evict closed `!IsWindow` HWNDs from Genie RAM & disk caches.
    pub fn prune_dead_windows(&self) {
        let _ = self.tx.try_send(GenieActorCmd::PruneDeadWindows);
    }

    /// Queues a minimize Genie transition triggered by an OS titlebar `_` button or `Win+Down` hook.
    pub fn minimize_from_hook(
        &self,
        hwnd: isize,
        snapshot: Option<WindowBgraSnapshot>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            return;
        }
        let icon_rect = to_genie_rect(icon_rect_px);
        if let Err(err) = self.tx.try_send(GenieActorCmd::Minimize {
            primary_hwnd: hwnd,
            all_hwnds: vec![hwnd],
            snapshot,
            icon_rect,
            dock_hwnd,
            duration_ms,
            reduce_motion: false,
            is_explicit: false,
        }) {
            eprintln!("[shell-app] genie hook minimize queue busy ({err}); falling back directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            let _ = minimize_window(hwnd);
        }
    }

    /// Queues an explicit minimize Genie transition initiated by clicking an active Dock icon or
    /// MenuBar `"win:minimize"`, suppressing duplicate `EVENT_SYSTEM_MINIMIZESTART` hook triggers.
    #[allow(clippy::too_many_arguments)]
    pub fn minimize_explicit(
        &self,
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
        snapshot: Option<WindowBgraSnapshot>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            let _min_anim = MinAnimateSuppressor::acquire();
            minimize_hwnd_group(primary_hwnd, &all_hwnds);
            return;
        }
        let icon_rect = to_genie_rect(icon_rect_px);
        let fallback_hwnds = all_hwnds.clone();
        if let Err(err) = self.tx.try_send(GenieActorCmd::Minimize {
            primary_hwnd,
            all_hwnds,
            snapshot,
            icon_rect,
            dock_hwnd,
            duration_ms,
            reduce_motion: false,
            is_explicit: true,
        }) {
            eprintln!("[shell-app] genie minimize queue busy ({err}); minimizing directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            minimize_hwnd_group(primary_hwnd, &fallback_hwnds);
        }
    }

    /// Queues a reverse restore Genie transition (`reverse = true`) when a real cached screenshot
    /// exists, or restores/relaunches directly (with UIPI elevated-window fallback) when uncached.
    pub fn restore(
        &self,
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            let _min_anim = MinAnimateSuppressor::acquire();
            let _ = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref());
            return;
        }
        let icon_rect = to_genie_rect(icon_rect_px);
        let fallback_relaunch = relaunch_path.clone();
        if let Err(err) = self.tx.try_send(GenieActorCmd::Restore {
            hwnd,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
            reduce_motion: false,
        }) {
            eprintln!("[shell-app] genie restore queue busy ({err}); restoring directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            let _ = restore_or_reopen_hwnd(hwnd, fallback_relaunch.as_deref());
        }
    }

    /// Queues a reverse Genie reveal animation (`reverse = true`) before unhiding a hidden app's
    /// windows and restoring Z-order / focus.
    #[allow(clippy::too_many_arguments)]
    pub fn unhide_and_focus(
        &self,
        focus_hwnd: isize,
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
            return;
        }
        let icon_rect = to_genie_rect(icon_rect_px);
        if let Err(err) = self.tx.try_send(GenieActorCmd::UnhideAndFocus {
            focus_hwnd,
            unhide_hwnds: unhide_hwnds.clone(),
            z_order_back_to_front: z_order_back_to_front.clone(),
            icon_rect,
            dock_hwnd,
            duration_ms,
            reduce_motion: false,
        }) {
            eprintln!("[shell-app] genie unhide queue busy ({err}); unhiding directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
        }
    }
}

#[inline]
fn to_genie_rect(rect_px: (f64, f64, f64, f64)) -> GenieRect {
    GenieRect {
        x: rect_px.0,
        y: rect_px.1,
        w: rect_px.2,
        h: rect_px.3,
    }
}

#[inline]
fn snapshot_to_genie_rect(snapshot: &WindowBgraSnapshot) -> GenieRect {
    GenieRect {
        x: f64::from(snapshot.x_px),
        y: f64::from(snapshot.y_px),
        w: f64::from(snapshot.w_px.max(1)),
        h: f64::from(snapshot.h_px.max(1)),
    }
}

#[derive(Debug, Default)]
struct GenieOverlayLifecycle {
    idle_deadline: Option<Instant>,
    retry_after: Option<Instant>,
}

impl GenieOverlayLifecycle {
    #[inline]
    fn can_attempt_create(&self, now: Instant) -> bool {
        self.retry_after.is_none_or(|until| now >= until)
    }

    #[inline]
    fn note_create_failed(&mut self, now: Instant) {
        self.retry_after = Some(now + GENIE_OVERLAY_RETRY_BACKOFF);
        self.idle_deadline = None;
    }

    #[inline]
    fn note_used(&mut self, now: Instant) {
        self.retry_after = None;
        self.idle_deadline = Some(now + GENIE_OVERLAY_IDLE_TIMEOUT);
    }

    #[inline]
    fn take_expired(&mut self, now: Instant) -> bool {
        if self.idle_deadline.is_some_and(|deadline| now >= deadline) {
            self.idle_deadline = None;
            true
        } else {
            false
        }
    }

    #[inline]
    fn idle_deadline(&self) -> Option<Instant> {
        self.idle_deadline
    }
}

#[inline]
fn compute_next_actor_deadline(
    delayed_pre_captures: &HashMap<isize, Instant>,
    overlay_idle_deadline: Option<Instant>,
) -> Option<Instant> {
    delayed_pre_captures
        .values()
        .copied()
        .chain(overlay_idle_deadline)
        .min()
}

fn ensure_genie_overlay<'a>(
    lifecycle: &mut GenieOverlayLifecycle,
    overlay: &'a mut Option<GpuGenieOverlay>,
    now: Instant,
) -> Option<&'a mut GpuGenieOverlay> {
    if overlay.is_none() {
        if !lifecycle.can_attempt_create(now) {
            return None;
        }
        match GpuGenieOverlay::new() {
            Ok(g) => {
                *overlay = Some(g);
                lifecycle.note_used(now);
            }
            Err(err) => {
                lifecycle.note_create_failed(now);
                eprintln!("[shell-app] GpuGenieOverlay::new failed: {err}");
                return None;
            }
        }
    } else {
        lifecycle.note_used(now);
    }
    overlay.as_mut()
}

fn minimize_hwnd_group(primary_hwnd: isize, all_hwnds: &[isize]) {
    let _ = minimize_foreground_app_windows(primary_hwnd, all_hwnds);
}

/// u = 1 convergence minimize for a Genie session: secondaries first, primary last, skipping
/// windows an earlier commit already minimized (Path B minimizes the primary right after Frame 0),
/// then waits for the primary to settle iconic. Returns the primary's final iconic state.
fn minimize_group_at_rest(primary_hwnd: isize, all_hwnds: &[isize]) -> bool {
    for h in order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds) {
        let _ = minimize_window(h);
    }
    wait_until_minimized(primary_hwnd, MINIMIZE_SETTLE_TIMEOUT, MINIMIZE_SETTLE_POLL);
    is_window_minimized(primary_hwnd) || !is_live_window(primary_hwnd)
}

/// Direct physical bypass minimize helper (secondary windows first, primary last; no Genie
/// overlay, no capture, no `WS_EX_LAYERED` cloaking) used when window animations are disabled or
/// Genie is inactive.
pub fn minimize_hwnd_group_direct(primary_hwnd: isize, all_hwnds: &[isize]) {
    minimize_hwnd_group(primary_hwnd, all_hwnds);
}

/// Pure, mockable abstraction over window-transition side effects used by integration tests to
/// verify the 100% physical no-animation bypass (zero overlay activation, zero thumbnail capture,
/// zero `SetLayeredWindowAttributes`, and bidirectional `MinAnimateSuppressor` synchronization).
#[allow(dead_code)]
pub trait WindowTransitionOps {
    type MinAnimateGuard;

    fn suppress_min_animate(&mut self) -> Self::MinAnimateGuard;
    fn capture_thumbnail(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot>;
    #[allow(clippy::too_many_arguments)]
    fn play_genie_overlay(
        &mut self,
        snapshot: &WindowBgraSnapshot,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reverse: bool,
        handoff: &mut dyn FnMut(),
    ) -> Result<(), String>;
    fn set_layered_window_attributes(&mut self, hwnd: isize, alpha: u8);
    fn minimize_single_window(&mut self, hwnd: isize);
    fn restore_or_reopen(&mut self, hwnd: isize, relaunch_path: Option<&Path>);
    fn unhide_and_focus_direct(
        &mut self,
        focus_hwnd: isize,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
    );
}

/// Pure helper enforcing zero thumbnail captures when `animations_disabled` is `true`.
#[allow(dead_code)]
pub fn execute_pre_capture_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    hwnd: isize,
) -> Option<WindowBgraSnapshot> {
    if hwnd == 0 || animations_disabled {
        return None;
    }
    ops.capture_thumbnail(hwnd)
}

/// Pure helper executing minimize transitions (or the 100% physical bypass when
/// `animations_disabled` is `true`, minimizing secondary windows before `primary_hwnd`).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_minimize_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    primary_hwnd: isize,
    all_hwnds: &[isize],
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
    is_explicit: bool,
) {
    let minimize_secondary_first = |o: &mut O| {
        for h in order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds) {
            o.minimize_single_window(h);
        }
    };

    if animations_disabled {
        if !is_explicit {
            return;
        }
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
        return;
    }

    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, false, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
    }
}

/// Pure helper executing restore transitions (returning `true` when delayed post-restore
/// pre-capture should be armed, `false` under the no-animation bypass).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_restore_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    hwnd: isize,
    relaunch_path: Option<&Path>,
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
) -> bool {
    if animations_disabled {
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
        return false;
    }
    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, true, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
    }
    true
}

/// Pure helper executing unhide-and-focus transitions (returning `true` when delayed post-unhide
/// pre-capture should be armed, `false` under the no-animation bypass).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_unhide_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    focus_hwnd: isize,
    unhide_hwnds: &[isize],
    z_order_back_to_front: &[isize],
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
) -> bool {
    if animations_disabled {
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
        return false;
    }
    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, true, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
    }
    true
}

/// Polls `IsIconic(hwnd)` briefly after `SC_MINIMIZE` so Path A only uncloaks `LayeredRestoreToken`
/// once the window has settled into its minimized state (or closed / timed out).
fn wait_until_minimized(hwnd: isize, timeout: Duration, poll_interval: Duration) -> bool {
    if hwnd == 0 || !is_live_window(hwnd) || is_window_minimized(hwnd) {
        return true;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        std::thread::sleep(poll_interval);
        if !is_live_window(hwnd) || is_window_minimized(hwnd) {
            return true;
        }
    }
    !is_live_window(hwnd) || is_window_minimized(hwnd)
}

/// Activates an already-unminimized, freshly uncloaked window without re-triggering minimize or
/// `SW_RESTORE` animations.
fn focus_uncloaked_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return;
    }
    let focused = unsafe { SetForegroundWindow(h) }.as_bool();
    if !focused {
        // Fallback to `focus_specific_hwnd` (`focus_window_hwnd`), which uses `AttachThreadInput`
        // + `BringWindowToTop` without re-triggering minimize/restore when `!IsIconic`.
        let _ = focus_specific_hwnd(hwnd);
    }
}

fn run_unhide_handoff(
    focus_hwnd: isize,
    unhide_hwnds: &[isize],
    z_order_back_to_front: &[isize],
) {
    let mut ops = Win32WindowActionOps;
    if !unhide_hwnds.is_empty() {
        let _ = ops.unhide_windows(unhide_hwnds);
    }
    if !z_order_back_to_front.is_empty() {
        let _ = ops.bring_to_front_preserving_z_order(z_order_back_to_front);
    }
    if focus_hwnd != 0 {
        let _ = ops.focus_window(focus_hwnd);
    }
}

const DELAYED_PRE_CAPTURE_DELAY: Duration = Duration::from_millis(420);
const PERIODIC_DEAD_HWND_PRUNE_INTERVAL: Duration = Duration::from_secs(15);
/// Idle FSM entries linger this long (snapshot lockout bookkeeping) before the periodic prune.
const GENIE_FSM_IDLE_GRACE: Duration = Duration::from_secs(2);

fn arm_delayed_pre_capture(delayed: &mut HashMap<isize, Instant>, hwnd: isize) {
    if hwnd != 0 {
        delayed.insert(hwnd, Instant::now() + DELAYED_PRE_CAPTURE_DELAY);
    }
}

/// Writes a RAM pre-capture only when the four-fold snapshot gate accepts it (IsIconic, extended
/// frame size, SC_RESTORE lockout, dead-body probe); a rejected frame never overwrites the
/// previous valid texture. Skips windows with a live Genie session (texture is locked in flight).
pub fn store_gated_pre_capture(
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    registry: &GenieRegistry,
    hwnd: isize,
    snapshot: WindowBgraSnapshot,
) -> bool {
    if registry.is_active(hwnd) {
        return false;
    }
    if !is_valid_window_snapshot_with(registry, hwnd, &snapshot).is_valid() {
        return false;
    }
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert_pre_capture(hwnd, snapshot);
    true
}

// ---------------------------------------------------------------------------
// Dual-Path Minimize / Restore / Unhide Execution Helpers
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Unified reversible Genie session (Path A cloaked / Path B uncloakable)
// ---------------------------------------------------------------------------

/// Win32 command the actor attaches a Genie session driver to. Both variants run the SAME
/// normalized `u in [0.0, 1.0]` session; the variant only picks the origin `u` (0.0 for a
/// collapse from the visible window, 1.0 for an expansion out of the Dock) and the texture source.
enum GenieSessionCommand {
    Minimize {
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
        snapshot: Option<WindowBgraSnapshot>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        is_explicit: bool,
    },
    Restore {
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
    },
}

/// Resolves a gated snapshot for a session collapsing from the visible desktop window (u = 0):
/// caller capture -> RAM/disk cache -> fresh single-frame WGC. Every candidate must pass the
/// four-fold [`is_valid_window_snapshot_with`] gate before it may become the session texture or
/// overwrite `last_valid_snapshot`; the first accepted capture is also stored as the pre-capture.
fn resolve_collapse_snapshot(
    hwnd: isize,
    try_fresh_wgc: bool,
    caller: Option<WindowBgraSnapshot>,
    registry: &GenieRegistry,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    dev: &ID3D11Device,
) -> Option<WindowBgraSnapshot> {
    let accept = |snap: WindowBgraSnapshot, store: bool| {
        if !is_valid_window_snapshot_with(registry, hwnd, &snap).is_valid() {
            if store {
                eprintln!(
                    "[shell-app] Genie snapshot for 0x{hwnd:X} rejected by the integrity gate; keeping the previous texture"
                );
            }
            return None;
        }
        if store {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert_pre_capture(hwnd, snap.clone());
        }
        Some(snap)
    };
    if let Some(snap) = caller
        && let Some(accepted) = accept(snap, true)
    {
        return Some(accepted);
    }
    let cached = cache.lock().unwrap_or_else(|e| e.into_inner()).lookup(hwnd);
    if let Some(snap) = cached
        && let Some(accepted) = accept(snap, false)
    {
        return Some(accepted);
    }
    if try_fresh_wgc
        && let Some(snap) = capture_single_bgra_frame_with_device(
            hwnd,
            Some(dev),
            PATH_B_MINIMIZE_CAPTURE_TIMEOUT,
        )
        && let Some(accepted) = accept(snap, true)
    {
        return Some(accepted);
    }
    None
}

/// Physical bypass when no valid texture exists: perform the target action directly under
/// `MinAnimateSuppressor` (zero overlay, zero stale texture) and settle the FSM.
#[allow(clippy::too_many_arguments)]
fn run_genie_session_bypass(
    hwnd: isize,
    all_hwnds: &[isize],
    target: GenieTarget,
    relaunch_path: Option<&Path>,
    registry: &GenieRegistry,
    now: Instant,
    delayed_pre_captures: &mut HashMap<isize, Instant>,
) {
    {
        let _min_anim = MinAnimateSuppressor::acquire();
        match target {
            GenieTarget::Minimized => minimize_hwnd_group(hwnd, all_hwnds),
            GenieTarget::Restored => {
                let _ = restore_or_reopen_hwnd(hwnd, relaunch_path);
            }
        }
    }
    registry.settle(hwnd, now);
    if target == GenieTarget::Restored {
        arm_delayed_pre_capture(delayed_pre_captures, hwnd);
    }
}

/// Session controller state shared by every Win32 commit of one reversible Genie session.
struct GenieSessionControllerImpl<'a> {
    hwnd: isize,
    all_hwnds: Vec<isize>,
    relaunch_path: Option<PathBuf>,
    registry: &'a GenieRegistry,
    planner: GenieHandoffPlanner,
    start_u: f32,
    icon_rect: Cell<GenieRect>,
    cloak_token: RefCell<Option<LayeredRestoreToken>>,
    capture_slot: RefCell<LiveCaptureSlot>,
    /// `MinAnimateSuppressor` held for the whole Path B `HandoffHold` (SC_RESTORE + cover).
    hold_min_anim: RefCell<Option<MinAnimateSuppressor>>,
    hold_fsm: RefCell<Option<HandoffHoldFsm>>,
    hold_started: Cell<Option<Instant>>,
    pre_restore_frame_seq: AtomicU64,
    last_tick: Cell<Instant>,
    prev_phase: Cell<GeniePhase>,
    /// Path A restore: keep the cached sheet until the first non-empty live frame latches.
    needs_first_visible_check: Cell<bool>,
    /// A convergence finalize executed; the next step atomically settles the FSM.
    pending_finish: Cell<bool>,
    final_target: Cell<Option<GenieTarget>>,
}

impl<'a> GenieSessionControllerImpl<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        hwnd: isize,
        all_hwnds: Vec<isize>,
        relaunch_path: Option<PathBuf>,
        registry: &'a GenieRegistry,
        cloak_token: Option<LayeredRestoreToken>,
        start_u: f32,
        is_iconic: bool,
        generation: u64,
        target: GenieTarget,
        icon_rect: GenieRect,
        now: Instant,
    ) -> Self {
        let path = if cloak_token.is_some() {
            GenieCloakPath::LayeredAlpha
        } else {
            GenieCloakPath::Uncloakable
        };
        Self {
            hwnd,
            all_hwnds,
            relaunch_path,
            registry,
            planner: GenieHandoffPlanner::new(path, is_iconic, generation, target),
            start_u,
            icon_rect: Cell::new(icon_rect),
            cloak_token: RefCell::new(cloak_token),
            capture_slot: RefCell::new(LiveCaptureSlot::default()),
            hold_min_anim: RefCell::new(None),
            hold_fsm: RefCell::new(None),
            hold_started: Cell::new(None),
            pre_restore_frame_seq: AtomicU64::new(0),
            last_tick: Cell::new(now),
            prev_phase: Cell::new(GeniePhase::Animating {
                target,
                u: start_u,
                velocity: 0.0,
                generation,
            }),
            needs_first_visible_check: Cell::new(false),
            pending_finish: Cell::new(false),
            final_target: Cell::new(None),
        }
    }

    // Cell accessors use Cell::get(&field) explicitly: the architecture lint forbids bare
    // no-argument .get() calls in production sources (WinRT blocking-completion redline).
    fn hold_started(&self) -> Option<Instant> {
        Cell::get(&self.hold_started)
    }

    fn needs_first_visible_check(&self) -> bool {
        Cell::get(&self.needs_first_visible_check)
    }

    fn is_pending_finish(&self) -> bool {
        Cell::get(&self.pending_finish)
    }

    fn current_icon_rect(&self) -> GenieRect {
        Cell::get(&self.icon_rect)
    }

    fn settled_target(&self) -> Option<GenieTarget> {
        Cell::get(&self.final_target)
    }

    fn ensure_cloak(&self) {
        if self.cloak_token.borrow().is_none() {
            *self.cloak_token.borrow_mut() = try_cloak_via_layered_alpha(self.hwnd);
        }
    }

    fn release_cloak(&self) {
        if let Some(token) = self.cloak_token.borrow_mut().take() {
            token.restore();
        }
    }

    fn acquire_hold_min_anim(&self) {
        if self.hold_min_anim.borrow().is_none() {
            *self.hold_min_anim.borrow_mut() = Some(MinAnimateSuppressor::acquire());
        }
    }

    /// Executes planner commands with real Win32 side effects (exactly-once per generation).
    fn execute(&mut self, commands: Vec<GenieWin32Command>, dev: &ID3D11Device) {
        for command in commands {
            match command {
                GenieWin32Command::CloakWindow => self.ensure_cloak(),
                GenieWin32Command::MinimizePrimaryNow
                | GenieWin32Command::MinimizePrimaryLeavingHold => {
                    // Path B: the primary vanishes under the opaque Frame 0 / hold cover before the
                    // sheet ever shrinks; secondary windows wait for the u = 1 convergence.
                    self.hold_fsm.borrow_mut().take();
                    self.hold_started.set(None);
                    if command == GenieWin32Command::MinimizePrimaryLeavingHold {
                        self.capture_slot.borrow_mut().close();
                    }
                    self.acquire_hold_min_anim();
                    let _ = minimize_window(self.hwnd);
                    self.planner.set_iconic(true);
                }
                GenieWin32Command::CommitRestore => {
                    // Path A at u <= 0.35: strictly non-blocking (< 0.1 ms) atomic restore so the
                    // sheet never stalls on the target UI thread. The window stays cloaked
                    // (LWA_ALPHA = 1) and only becomes the live WGC source from here on.
                    let _guard = MinAnimateSuppressor::acquire();
                    self.registry
                        .note_sc_restore_sent(self.hwnd, Instant::now());
                    let _ = restore_minimized_window_atomic(self.hwnd);
                    self.needs_first_visible_check.set(true);
                }
                GenieWin32Command::PathASettleMinimized => {
                    let guard = MinAnimateSuppressor::acquire();
                    let iconic = minimize_group_at_rest(self.hwnd, &self.all_hwnds);
                    self.planner.set_iconic(iconic);
                    drop(guard);
                    self.capture_slot.borrow_mut().close();
                    self.release_cloak();
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathASettleRestored => {
                    let guard = MinAnimateSuppressor::acquire();
                    if is_window_minimized(self.hwnd) {
                        self.registry
                            .note_sc_restore_sent(self.hwnd, Instant::now());
                        let _ = restore_or_reopen_hwnd(
                            self.hwnd,
                            self.relaunch_path.as_deref(),
                        );
                    }
                    drop(guard);
                    self.capture_slot.borrow_mut().close();
                    self.release_cloak();
                    focus_uncloaked_window(self.hwnd);
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathBSettleMinimized => {
                    let guard = MinAnimateSuppressor::acquire();
                    let iconic = minimize_group_at_rest(self.hwnd, &self.all_hwnds);
                    drop(guard);
                    self.planner.set_iconic(iconic);
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathBSettleRestored => {
                    // Enter HandoffHold: the opaque u = 0 cover stays HWND_TOPMOST while a single
                    // SC_RESTORE runs underneath; WGC proves the real window painted before the
                    // dissolve. pre_restore_frame_seq is sampled strictly BEFORE the restore.
                    self.registry.enter_hold(self.hwnd);
                    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
                    fsm.begin_hold();
                    *self.hold_fsm.borrow_mut() = Some(fsm);
                    self.hold_started.set(Some(Instant::now()));
                    self.pre_restore_frame_seq.store(
                        self.capture_slot
                            .borrow()
                            .capture
                            .as_ref()
                            .map_or(0, LiveWindowCapture::frame_seq),
                        Ordering::Release,
                    );
                    self.acquire_hold_min_anim();
                    self.registry
                        .note_sc_restore_sent(self.hwnd, Instant::now());
                    let _ = restore_or_reopen_hwnd(self.hwnd, self.relaunch_path.as_deref());
                    ensure_path_b_wgc_probe(&self.capture_slot, self.hwnd, dev);
                }
            }
        }
    }

    /// After a convergence finalize: settle atomically iff the generation is still current,
    /// otherwise the user flipped during the blocking Win32 work and the sheet keeps flying.
    fn try_finish(&mut self, target: GenieTarget, now: Instant) -> GenieSessionStep {
        self.pending_finish.set(false);
        if self.registry.settle_if_unchanged(self.hwnd, self.planner.generation(), now) {
            self.final_target.set(Some(target));
            return GenieSessionStep::Finish;
        }
        let next = match self.registry.peek(self.hwnd) {
            GeniePhase::Animating {
                target,
                generation,
                ..
            } => Some((generation, target)),
            _ => None,
        };
        let Some((generation, new_target)) = next else {
            self.final_target.set(Some(target));
            return GenieSessionStep::Finish;
        };
        let iconic_now = is_window_minimized(self.hwnd) || !is_live_window(self.hwnd);
        self.planner.on_reopened(generation, new_target, iconic_now);
        if self.planner.path() == GenieCloakPath::LayeredAlpha {
            // iconic -> zero-flash cloak; otherwise the opaque u = 0 sheet hides the re-cloak.
            self.ensure_cloak();
        }
        self.hold_fsm.borrow_mut().take();
        self.hold_started.set(None);
        self.hold_min_anim.borrow_mut().take();
        self.last_tick.set(now);
        let u = self.registry.peek(self.hwnd).u().unwrap_or(self.start_u);
        GenieSessionStep::Render { u, opacity: 1.0 }
    }

    /// Readiness verdict of the WGC frame drained by this tick's `poll_live_frame` (never a
    /// second drain: both observe the same frame).
    fn poll_handoff_ready(&mut self) -> bool {
        self.capture_slot.borrow_mut().take_handoff_ready()
    }

    fn hold_tick(
        &mut self,
        frame: GenieSessionFrame,
    ) -> GenieSessionStep {
        let now = frame.now;
        self.last_tick.set(now);
        let Some(hold_started) = self.hold_started() else {
            return GenieSessionStep::Hold { opacity: 1.0 };
        };
        let wgc_new_frame = self.poll_handoff_ready();
        let elapsed_ms = now
            .saturating_duration_since(hold_started)
            .as_millis()
            .min(u128::from(u32::MAX)) as u32;
        let (step, complete) = {
            let mut slot = self.hold_fsm.borrow_mut();
            let Some(fsm) = slot.as_mut() else {
                return GenieSessionStep::Hold { opacity: 1.0 };
            };
            match fsm.phase() {
                HandoffPhase::Holding => {
                    // WGC FIRST (latched by this tick's live poll), then the previous DwmFlush:
                    // the fresh frame has been drawn and flushed before any dissolve frame.
                    fsm.on_hold_tick(wgc_new_frame, frame.dwm_flushed, elapsed_ms);
                    (GenieSessionStep::Hold { opacity: fsm.opacity() }, false)
                }
                HandoffPhase::Dissolving => {
                    let (alpha, next) = fsm.advance_dissolve_frame();
                    (
                        GenieSessionStep::Hold { opacity: alpha },
                        next == HandoffPhase::Complete,
                    )
                }
                HandoffPhase::Animating | HandoffPhase::Complete => {
                    (GenieSessionStep::Hold { opacity: fsm.opacity() }, true)
                }
            }
        };
        if complete {
            self.hold_min_anim.borrow_mut().take();
            return self.try_finish(GenieTarget::Restored, now);
        }
        step
    }

    /// Error-path cleanup after a failed play: never leave a window cloaked, stuck mid-transition,
    /// or with a live FSM entry.
    fn emergency_cleanup(&mut self) {
        self.hold_fsm.borrow_mut().take();
        self.hold_started.set(None);
        self.capture_slot.borrow_mut().close();
        let target = self.registry.peek(self.hwnd).target();
        let iconic = is_window_minimized(self.hwnd);
        {
            let _guard = MinAnimateSuppressor::acquire();
            match target {
                Some(GenieTarget::Minimized) if !iconic => {
                    minimize_hwnd_group(self.hwnd, &self.all_hwnds);
                    wait_until_minimized(
                        self.hwnd,
                        MINIMIZE_SETTLE_TIMEOUT,
                        MINIMIZE_SETTLE_POLL,
                    );
                }
                Some(GenieTarget::Restored) if iconic => {
                    let _ = restore_or_reopen_hwnd(self.hwnd, self.relaunch_path.as_deref());
                }
                _ => {}
            }
        }
        self.release_cloak();
        if target == Some(GenieTarget::Restored) && !is_window_minimized(self.hwnd) {
            focus_uncloaked_window(self.hwnd);
        }
        self.registry.settle(self.hwnd, Instant::now());
    }
}

impl GenieSessionController for GenieSessionControllerImpl<'_> {
    fn initial_u(&self) -> f32 {
        self.start_u
    }

    fn waits_vblank_after_frame0(&self) -> bool {
        self.planner.path() == GenieCloakPath::Uncloakable
            && self.start_u <= GENIE_SETTLE_EPS_U
            && !self.planner.flags().is_iconic
    }

    fn on_after_frame0(&mut self, dev: &ID3D11Device) {
        let target = self
            .registry
            .peek(self.hwnd)
            .target()
            .unwrap_or(GenieTarget::Minimized);
        let commands = self.planner.on_after_frame0(target, self.start_u);
        self.execute(commands, dev);
    }

    fn poll_live_frame(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate> {
        match self.planner.path() {
            GenieCloakPath::LayeredAlpha => {
                // Path A: stream live WGC whenever the real window is non-iconic (cloaked at
                // LWA_ALPHA = 1, invisible). IsIconic here is only the WGC bind precondition
                // (WGC cannot attach to a minimized window); never a click-intent input.
                let iconic = is_window_minimized(self.hwnd);
                let should_start = self
                    .capture_slot
                    .borrow_mut()
                    .should_start_lazy_capture(iconic);
                if should_start {
                    match LiveWindowCapture::start(self.hwnd, Some(dev)) {
                        Ok(cap) => self.capture_slot.borrow_mut().set_capture(cap),
                        Err(err) => eprintln!(
                            "[shell-app] Genie Path A WGC start failed for 0x{:X}: {err}",
                            self.hwnd as usize
                        ),
                    }
                }
                self.capture_slot.borrow_mut().poll_live_update(
                    self.hwnd,
                    self.needs_first_visible_check(),
                    dev,
                    ctx,
                )
            }
            GenieCloakPath::Uncloakable => {
                if self.hold_fsm.borrow().is_none() {
                    return None;
                }
                ensure_path_b_wgc_probe(&self.capture_slot, self.hwnd, dev);
                self.capture_slot.borrow_mut().poll_live_update_for_handoff(
                    self.hwnd,
                    self.pre_restore_frame_seq.load(Ordering::Acquire),
                    dev,
                    ctx,
                )
            }
        }
    }

    fn tick(
        &mut self,
        dev: &ID3D11Device,
        _ctx: &ID3D11DeviceContext,
        frame: GenieSessionFrame,
    ) -> GenieSessionStep {
        let now = frame.now;
        let phase = self.registry.peek(self.hwnd);
        let prev = self.prev_phase.replace(phase);
        if let Some(slot) = self.registry.take_dock_slot_override(self.hwnd) {
            self.icon_rect.set(to_genie_rect(slot));
        }
        match phase {
            GeniePhase::Idle => GenieSessionStep::Finish,
            GeniePhase::HandoffHold { .. } => self.hold_tick(frame),
            GeniePhase::Animating { .. } => {
                let dt = now
                    .saturating_duration_since(self.last_tick.replace(now))
                    .as_secs_f32();
                let tick = self.registry.tick(self.hwnd, dt);
                let commands = self.planner.on_tick(&tick, prev);
                self.execute(commands, dev);
                if self.is_pending_finish() {
                    return self.try_finish(tick.target, now);
                }
                if matches!(
                    self.registry.peek(self.hwnd),
                    GeniePhase::HandoffHold { .. }
                ) {
                    return GenieSessionStep::Hold { opacity: 1.0 };
                }
                GenieSessionStep::Render {
                    u: tick.u,
                    opacity: 1.0,
                }
            }
        }
    }

    fn dock_slot(&self) -> Option<GenieRect> {
        Some(self.current_icon_rect())
    }
}

/// Runs one reversible Genie session for `cmd`: the single authoritative FSM drives the sheet
/// over `u in [0.0, 1.0]`, re-uses the bound texture across any number of mid-flight reversals,
/// and emits Win32 `SC_MINIMIZE` / `SC_RESTORE` only at generation-tagged commit points.
#[allow(clippy::too_many_arguments)]
fn run_genie_session(
    cmd: GenieSessionCommand,
    now_tick: Instant,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    pre_capture_at: &mut HashMap<isize, Instant>,
    delayed_pre_captures: &mut HashMap<isize, Instant>,
    recent_explicit_min: &mut HashMap<isize, Instant>,
    disk_cache_dirty: &mut bool,
    overlay_lifecycle: &mut GenieOverlayLifecycle,
    overlay: &mut Option<GpuGenieOverlay>,
) {
    let (
        hwnd,
        all_hwnds,
        caller_snapshot,
        relaunch_path,
        icon_rect,
        dock_hwnd,
        duration_ms,
        is_explicit,
        cmd_target,
    ): (_, _, _, _, _, _, _, _, GenieTarget) = match cmd {
        GenieSessionCommand::Minimize {
            primary_hwnd,
            all_hwnds,
            snapshot,
            icon_rect,
            dock_hwnd,
            duration_ms,
            is_explicit,
        } => (
            primary_hwnd,
            all_hwnds,
            snapshot,
            None,
            icon_rect,
            dock_hwnd,
            duration_ms,
            is_explicit,
            GenieTarget::Minimized,
        ),
        GenieSessionCommand::Restore {
            hwnd,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
        } => (
            hwnd,
            Vec::new(),
            None,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
            true,
            GenieTarget::Restored,
        ),
    };
    if hwnd == 0 {
        if cmd_target == GenieTarget::Minimized && is_explicit {
            let _min_anim = MinAnimateSuppressor::acquire();
            minimize_hwnd_group(hwnd, &all_hwnds);
        }
        return;
    }
    pre_capture_at.remove(&hwnd);
    delayed_pre_captures.remove(&hwnd);
    if cmd_target == GenieTarget::Minimized {
        if !is_explicit && recent_explicit_min.contains_key(&hwnd) {
            return;
        }
        if is_explicit {
            recent_explicit_min.insert(hwnd, now_tick);
            for &h in &all_hwnds {
                recent_explicit_min.insert(h, now_tick);
            }
        }
    }
    let duration = Duration::from_millis(u64::from(duration_ms.max(80)));
    let registry: &GenieRegistry = global_genie_registry();

    // Attach the driver: open the session unless a Dock click already did (then honour its live
    // target, which may already have been flipped before this command was dequeued).
    let was_idle = registry.peek(hwnd) == GeniePhase::Idle;
    if was_idle {
        registry.begin_session(hwnd, cmd_target, cmd_target.origin_u(), duration);
    }
    let Some((target, start_u, generation)) = registry.with(hwnd, |f| match f.phase() {
        GeniePhase::Animating {
            target,
            u,
            generation,
            ..
        } => Some((target, u, generation)),
        _ => None,
    }) else {
        registry.settle(hwnd, now_tick);
        return;
    };

    // Stale-command reconciliation for sessions this command opened: another path may already
    // have moved the window to the target (Win32 is only consulted while Idle).
    let is_iconic_now = is_window_minimized(hwnd);
    if was_idle {
        let already_there = matches!(
            (cmd_target, is_iconic_now),
            (GenieTarget::Minimized, true) | (GenieTarget::Restored, false)
        );
        if already_there {
            registry.settle(hwnd, now_tick);
            if cmd_target == GenieTarget::Restored {
                focus_uncloaked_window(hwnd);
                arm_delayed_pre_capture(delayed_pre_captures, hwnd);
            }
            return;
        }
    }
    if (start_u - target.u()).abs() <= f32::EPSILON {
        // Flipped before the driver attached: a net no-op with zero overlay and zero Win32 calls.
        registry.settle_if_unchanged(hwnd, generation, now_tick);
        return;
    }

    let expanding = target == GenieTarget::Restored && start_u >= 0.5;
    let Some(gpu) = ensure_genie_overlay(overlay_lifecycle, overlay, now_tick) else {
        run_genie_session_bypass(
            hwnd,
            &all_hwnds,
            target,
            relaunch_path.as_deref(),
            registry,
            now_tick,
            delayed_pre_captures,
        );
        return;
    };

    // Texture source. Expanding out of the Dock re-uses the cached minimized snapshot (purging a
    // dead body left by an older build); collapsing resolves a gated fresh capture.
    let mut snapshot: Option<WindowBgraSnapshot> = None;
    if expanding {
        let cached = cache.lock().unwrap_or_else(|e| e.into_inner()).lookup(hwnd);
        match cached {
            Some(snap)
                if window_snapshot_body_is_dead(snap.width, snap.height, snap.w_px, &snap.bgra) =>
            {
                eprintln!(
                    "[shell-app] Genie cached snapshot for 0x{hwnd:X} is a dead frame; purging"
                );
                cache.lock().unwrap_or_else(|e| e.into_inner()).remove(hwnd);
            }
            other => snapshot = other,
        }
    } else {
        snapshot = resolve_collapse_snapshot(
            hwnd,
            minimize_route_allows_live_wgc(is_explicit, is_iconic_now),
            caller_snapshot,
            registry,
            cache,
            gpu.d3d11_device(),
        );
    }
    let Some(snapshot) = snapshot else {
        run_genie_session_bypass(
            hwnd,
            &all_hwnds,
            target,
            relaunch_path.as_deref(),
            registry,
            now_tick,
            delayed_pre_captures,
        );
        return;
    };

    let win_rect = snapshot_to_genie_rect(&snapshot);
    let look = GenieLook::for_window(win_rect, snapshot.is_maximized);
    // Path A (cloakable): the real window sits at LWA_ALPHA = 1 for the whole session, so
    // mid-flight reversals issue zero SC commands. Path B (UpdateLayeredWindow / UIPI / OS hook):
    // uncloakable, minimized right after Frame 0 and restored only under the opaque hold.
    let cloak_token = if is_explicit {
        try_cloak_via_layered_alpha(hwnd)
    } else {
        None
    };
    let mut controller = GenieSessionControllerImpl::new(
        hwnd,
        all_hwnds,
        relaunch_path,
        registry,
        cloak_token,
        start_u,
        is_window_minimized(hwnd),
        generation,
        target,
        icon_rect,
        Instant::now(),
    );
    let start_commands = controller.planner.on_session_start();
    controller.execute(start_commands, gpu.d3d11_device());

    let play_res = gpu.play_reversible_session(
        &snapshot.bgra,
        snapshot.width,
        snapshot.height,
        win_rect,
        icon_rect,
        look,
        false,
        dock_hwnd,
        &mut controller,
    );

    controller.capture_slot.borrow_mut().close();
    controller.hold_min_anim.borrow_mut().take();
    if let Err(err) = &play_res {
        eprintln!("[shell-app] Genie session for 0x{hwnd:X} failed: {err}");
        controller.emergency_cleanup();
    }
    let final_target = controller.settled_target();
    drop(controller);
    overlay_lifecycle.note_used(Instant::now());

    // Post-session cache bookkeeping, strictly once the FSM has settled.
    if !registry.is_active(hwnd) {
        match final_target {
            Some(GenieTarget::Minimized) => {
                let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                if guard.promote_to_minimized(hwnd).is_none() {
                    guard.insert(hwnd, snapshot);
                }
                *disk_cache_dirty = true;
            }
            Some(GenieTarget::Restored) => {
                cache.lock().unwrap_or_else(|e| e.into_inner()).remove(hwnd);
                arm_delayed_pre_capture(delayed_pre_captures, hwnd);
            }
            None => {}
        }
    }
}
#[allow(clippy::too_many_arguments)]
fn handle_unhide_and_focus(
    focus_hwnd: isize,
    unhide_hwnds: Vec<isize>,
    z_order_back_to_front: Vec<isize>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
    reduce_motion: bool,
    now_tick: Instant,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    pre_capture_at: &mut HashMap<isize, Instant>,
    delayed_pre_captures: &mut HashMap<isize, Instant>,
    overlay_lifecycle: &mut GenieOverlayLifecycle,
    overlay: &mut Option<GpuGenieOverlay>,
) {
    pre_capture_at.remove(&focus_hwnd);
    for &h in &unhide_hwnds {
        pre_capture_at.remove(&h);
    }
    let cached_snapshot = {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.lookup(focus_hwnd)
    };
    let Some(snapshot) = cached_snapshot else {
        {
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
        }
        arm_delayed_pre_capture(delayed_pre_captures, focus_hwnd);
        return;
    };

    let win_rect = snapshot_to_genie_rect(&snapshot);
    let look = GenieLook::for_window(win_rect, snapshot.is_maximized);

    if let Some(gpu) = ensure_genie_overlay(overlay_lifecycle, overlay, now_tick) {
        let min_anim_slot: RefCell<Option<MinAnimateSuppressor>> = RefCell::new(None);
        let handoff_ran = AtomicBool::new(false);
        let handoff_unhide = unhide_hwnds.clone();
        let handoff_z = z_order_back_to_front.clone();
        // Same WGC frame-delta gate as Path B restore: historical pool frames never end the hold.
        let capture_slot: RefCell<LiveCaptureSlot> = RefCell::new(LiveCaptureSlot::default());
        let pre_restore_frame_seq = AtomicU64::new(0);

        let play_res = {
            let min_anim_ref = &min_anim_slot;
            let handoff_ran_ref = &handoff_ran;
            let capture_ref = &capture_slot;
            let pre_seq_ref = &pre_restore_frame_seq;
            let end_handoff = move |dev: &ID3D11Device| {
                handoff_ran_ref.store(true, Ordering::Release);
                let guard = MinAnimateSuppressor::acquire();
                *min_anim_ref.borrow_mut() = Some(guard);
                pre_seq_ref.store(
                    capture_ref
                        .borrow()
                        .capture
                        .as_ref()
                        .map_or(0, LiveWindowCapture::frame_seq),
                    Ordering::Release,
                );
                run_unhide_handoff(focus_hwnd, &handoff_unhide, &handoff_z);
                ensure_path_b_wgc_probe(capture_ref, focus_hwnd, dev);
            };
            let mut poll_ready = move |dev: &ID3D11Device, ctx: &ID3D11DeviceContext| {
                ensure_path_b_wgc_probe(capture_ref, focus_hwnd, dev);
                capture_ref
                    .borrow_mut()
                    .poll_visible_ready(
                        focus_hwnd,
                        pre_seq_ref.load(Ordering::Acquire),
                        dev,
                        ctx,
                    )
            };
            let callbacks = GenieAnimationCallbacks {
                on_after_frame0: None,
                on_poll_live_frame: None,
                on_end_handoff: Some(Box::new(end_handoff)),
                poll_handoff_ready: Some(&mut poll_ready),
            };
            gpu.play_animation_with_handoff(
                &snapshot.bgra,
                snapshot.width,
                snapshot.height,
                win_rect,
                icon_rect,
                look,
                duration_ms,
                reduce_motion,
                dock_hwnd,
                GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()),
                callbacks,
            )
        };

        let mut unhide_cap_to_close = std::mem::take(&mut *capture_slot.borrow_mut());
        unhide_cap_to_close.close();

        if let Err(err) = play_res {
            eprintln!("[shell-app] Genie unhide play failed: {err}");
            if !handoff_ran.load(Ordering::Acquire) {
                if min_anim_slot.borrow().is_none() {
                    let guard = MinAnimateSuppressor::acquire();
                    *min_anim_slot.borrow_mut() = Some(guard);
                }
                run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
            }
        }
        drop(min_anim_slot);
        overlay_lifecycle.note_used(Instant::now());
    } else {
        let _min_anim = MinAnimateSuppressor::acquire();
        run_unhide_handoff(focus_hwnd, &unhide_hwnds, &z_order_back_to_front);
    }

    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(focus_hwnd);
        for &h in &unhide_hwnds {
            guard.remove(h);
        }
    }
    arm_delayed_pre_capture(delayed_pre_captures, focus_hwnd);
}

// ---------------------------------------------------------------------------
// Actor Thread Lifecycle Guard
// ---------------------------------------------------------------------------

/// RAII thread ownership guard for the background Genie GPU animator actor.
pub struct GenieActorGuard {
    tx: SyncSender<GenieActorCmd>,
    thread: Option<JoinHandle<()>>,
}

impl GenieActorGuard {
    /// Spawns `"rune-genie-actor"` (MTA for WIC PNG disk spill, WGC live capture, and lazy D3D11
    /// overlay) with animations enabled by default and returns `(guard, client)`.
    #[allow(dead_code)]
    pub fn start() -> Result<(Self, GenieActorClient), std::io::Error> {
        Self::start_with_animations_disabled(Arc::new(AtomicBool::new(false)))
    }

    /// Spawns `"rune-genie-actor"` bound to a shared lock-free `animations_disabled` flag so
    /// disabling animations dynamically bypasses all overlays, captures, and `WS_EX_LAYERED`
    /// cloaks instantaneously without polling.
    pub fn start_with_animations_disabled(
        animations_disabled: Arc<AtomicBool>,
    ) -> Result<(Self, GenieActorClient), std::io::Error> {
        let (tx, rx) = mpsc::sync_channel::<GenieActorCmd>(32);
        let shared_cache = Arc::new(Mutex::new(GenieSnapshotCache::default()));
        let client = GenieActorClient {
            tx: tx.clone(),
            preview_cache: Arc::clone(&shared_cache),
            animations_disabled: Arc::clone(&animations_disabled),
        };
        let thread = std::thread::Builder::new()
            .name("rune-genie-actor".into())
            .spawn(move || {
                let _com = ComGuard::init_mta();
                let cache = shared_cache;
                let mut pre_capture_at: HashMap<isize, Instant> = HashMap::new();
                let mut delayed_pre_captures: HashMap<isize, Instant> = HashMap::new();
                let mut recent_explicit_min: HashMap<isize, Instant> = HashMap::new();
                let mut last_dead_prune = Instant::now();
                let mut disk_cache_dirty = false;
                let mut overlay_lifecycle = GenieOverlayLifecycle::default();
                let mut overlay: Option<GpuGenieOverlay> = None;

                loop {
                    let now_before_wait = Instant::now();
                    let next_due = compute_next_actor_deadline(
                        &delayed_pre_captures,
                        overlay.as_ref().and_then(|_| overlay_lifecycle.idle_deadline()),
                    );
                    let next_cmd = match next_due {
                        Some(deadline) => {
                            let wait = deadline.saturating_duration_since(now_before_wait);
                            match rx.recv_timeout(wait) {
                                Ok(cmd) => Some(cmd),
                                Err(mpsc::RecvTimeoutError::Timeout) => None,
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        None => match rx.recv() {
                            Ok(cmd) => Some(cmd),
                            Err(_) => break,
                        },
                    };

                    let now_tick = Instant::now();
                    let anim_disabled = animations_disabled.load(Ordering::Acquire);
                    if overlay.is_some()
                        && (anim_disabled || overlay_lifecycle.take_expired(now_tick))
                    {
                        overlay = None;
                    }
                    recent_explicit_min.retain(|_, ts| {
                        now_tick.saturating_duration_since(*ts) < SELF_MINIMIZE_SUPPRESS_WINDOW
                    });

                    if anim_disabled {
                        delayed_pre_captures.clear();
                    } else if !delayed_pre_captures.is_empty() {
                        let due_hwnds: Vec<isize> = delayed_pre_captures
                            .iter()
                            .filter(|(_, due)| now_tick >= **due)
                            .map(|(&h, _)| h)
                            .collect();
                        let registry = global_genie_registry();
                        for due_hwnd in due_hwnds {
                            delayed_pre_captures.remove(&due_hwnd);
                            pre_capture_at.insert(due_hwnd, now_tick);
                            if let Some(snap) = capture_window_bgra(due_hwnd) {
                                store_gated_pre_capture(&cache, registry, due_hwnd, snap);
                            }
                        }
                    }

                    if now_tick.saturating_duration_since(last_dead_prune)
                        >= PERIODIC_DEAD_HWND_PRUNE_INTERVAL
                    {
                        last_dead_prune = now_tick;
                        {
                            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                            if disk_cache_dirty {
                                let _ = guard.prune_dead_windows();
                                if guard.is_empty() {
                                    disk_cache_dirty = false;
                                }
                            } else {
                                let _ = guard.prune_dead_ram_only();
                            }
                        }
                        delayed_pre_captures.retain(|&h, _| is_live_window(h));
                        pre_capture_at.retain(|_, ts| {
                            now_tick.saturating_duration_since(*ts) < Duration::from_secs(60)
                        });
                        global_genie_registry().prune(now_tick, GENIE_FSM_IDLE_GRACE);
                    }

                    let Some(cmd) = next_cmd else {
                        continue;
                    };

                    match cmd {
                        GenieActorCmd::PreCapture { hwnd, force } => {
                            if hwnd == 0 || anim_disabled || global_genie_registry().is_active(hwnd)
                            {
                                continue;
                            }
                            let throttle = if force {
                                PRE_CAPTURE_MOVE_THROTTLE
                            } else {
                                PRE_CAPTURE_THROTTLE
                            };
                            if let Some((_, last_at)) = pre_capture_at.get_key_value(&hwnd)
                                && now_tick.saturating_duration_since(*last_at) < throttle
                            {
                                continue;
                            }
                            if pre_capture_at.len() >= PRE_CAPTURE_PRUNE_LIMIT {
                                pre_capture_at.retain(|_, ts| {
                                    now_tick.saturating_duration_since(*ts)
                                        < Duration::from_secs(60)
                                });
                            }
                            pre_capture_at.insert(hwnd, now_tick);
                            if let Some(snap) = capture_window_bgra(hwnd) {
                                store_gated_pre_capture(
                                    &cache,
                                    global_genie_registry(),
                                    hwnd,
                                    snap,
                                );
                            }
                        }
                        GenieActorCmd::CachePreCapture { hwnd, snapshot } => {
                            if hwnd != 0 && !anim_disabled {
                                pre_capture_at.insert(hwnd, now_tick);
                                store_gated_pre_capture(
                                    &cache,
                                    global_genie_registry(),
                                    hwnd,
                                    snapshot,
                                );
                            }
                        }
                        GenieActorCmd::Minimize {
                            primary_hwnd,
                            all_hwnds,
                            snapshot,
                            icon_rect,
                            dock_hwnd,
                            duration_ms,
                            reduce_motion,
                            is_explicit,
                        } => {
                            if anim_disabled || reduce_motion {
                                if is_explicit {
                                    let _min_anim = MinAnimateSuppressor::acquire();
                                    minimize_hwnd_group(primary_hwnd, &all_hwnds);
                                }
                                continue;
                            }
                            run_genie_session(
                                GenieSessionCommand::Minimize {
                                    primary_hwnd,
                                    all_hwnds,
                                    snapshot,
                                    icon_rect,
                                    dock_hwnd,
                                    duration_ms,
                                    is_explicit,
                                },
                                now_tick,
                                &cache,
                                &mut pre_capture_at,
                                &mut delayed_pre_captures,
                                &mut recent_explicit_min,
                                &mut disk_cache_dirty,
                                &mut overlay_lifecycle,
                                &mut overlay,
                            );
                        }
                        GenieActorCmd::Restore {
                            hwnd,
                            relaunch_path,
                            icon_rect,
                            dock_hwnd,
                            duration_ms,
                            reduce_motion,
                        } => {
                            if anim_disabled || reduce_motion {
                                {
                                    let _min_anim = MinAnimateSuppressor::acquire();
                                    let _ = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref());
                                }
                                cache.lock().unwrap_or_else(|e| e.into_inner()).remove(hwnd);
                                continue;
                            }
                            run_genie_session(
                                GenieSessionCommand::Restore {
                                    hwnd,
                                    relaunch_path,
                                    icon_rect,
                                    dock_hwnd,
                                    duration_ms,
                                },
                                now_tick,
                                &cache,
                                &mut pre_capture_at,
                                &mut delayed_pre_captures,
                                &mut recent_explicit_min,
                                &mut disk_cache_dirty,
                                &mut overlay_lifecycle,
                                &mut overlay,
                            );
                        }
                        GenieActorCmd::UnhideAndFocus {
                            focus_hwnd,
                            unhide_hwnds,
                            z_order_back_to_front,
                            icon_rect,
                            dock_hwnd,
                            duration_ms,
                            reduce_motion,
                        } => {
                            if anim_disabled || reduce_motion {
                                {
                                    let _min_anim = MinAnimateSuppressor::acquire();
                                    run_unhide_handoff(
                                        focus_hwnd,
                                        &unhide_hwnds,
                                        &z_order_back_to_front,
                                    );
                                }
                                {
                                    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                                    guard.remove(focus_hwnd);
                                    for &h in &unhide_hwnds {
                                        guard.remove(h);
                                    }
                                }
                                continue;
                            }
                            handle_unhide_and_focus(
                                focus_hwnd,
                                unhide_hwnds,
                                z_order_back_to_front,
                                icon_rect,
                                dock_hwnd,
                                duration_ms,
                                false,
                                now_tick,
                                &cache,
                                &mut pre_capture_at,
                                &mut delayed_pre_captures,
                                &mut overlay_lifecycle,
                                &mut overlay,
                            );
                        }
                        GenieActorCmd::PruneDeadWindows => {
                            last_dead_prune = now_tick;
                            {
                                let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                                if disk_cache_dirty {
                                    let _ = guard.prune_dead_windows();
                                    if guard.is_empty() {
                                        disk_cache_dirty = false;
                                    }
                                } else {
                                    let _ = guard.prune_dead_ram_only();
                                }
                            }
                            delayed_pre_captures.retain(|&h, _| is_live_window(h));
                            pre_capture_at.retain(|_, ts| {
                                now_tick.saturating_duration_since(*ts) < Duration::from_secs(60)
                            });
                        }
                        GenieActorCmd::Shutdown => break,
                    }
                }
                drop(overlay);
            })?;

        Ok((
            Self {
                tx,
                thread: Some(thread),
            },
            client,
        ))
    }
}

impl Drop for GenieActorGuard {
    fn drop(&mut self) {
        let _ = self.tx.try_send(GenieActorCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_compositor::{HandoffPhase, HandoffReleaseReason};
    use shell_win32::{
        CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG, LayeredCloakLedger, LayeredWindowOps, MinAnimateOps,
        MinAnimateState, SavedLayeredAttributes, WS_EX_LAYERED_BIT,
    };

    // -----------------------------------------------------------------------
    // Deterministic Mock Win32 Ops for Dual-Path & Safety Guard Integration Tests
    // -----------------------------------------------------------------------

    #[derive(Debug, Clone)]
    struct MockLayeredWindow {
        alive: bool,
        ex_style: isize,
        layered_attrs: Option<SavedLayeredAttributes>,
        fail_set_ex_style: bool,
        fail_set_layered: bool,
    }

    impl MockLayeredWindow {
        fn normal(ex_style: isize) -> Self {
            Self {
                alive: true,
                ex_style,
                layered_attrs: None,
                fail_set_ex_style: false,
                fail_set_layered: false,
            }
        }

        fn update_layered(extra_ex_style: isize) -> Self {
            Self {
                alive: true,
                ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
                // UpdateLayeredWindow (e.g. WeChat): WS_EX_LAYERED is set, yet
                // GetLayeredWindowAttributes returns FALSE/None.
                layered_attrs: None,
                fail_set_ex_style: false,
                fail_set_layered: false,
            }
        }

        fn uipi_fail_set_layered(ex_style: isize) -> Self {
            Self {
                alive: true,
                ex_style,
                layered_attrs: None,
                fail_set_ex_style: false,
                fail_set_layered: true,
            }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum MockLayeredCall {
        GetExStyle(isize),
        SetExStyle(isize, isize),
        GetLayered(isize),
        SetLayered(isize, u32, u8, u32),
    }

    #[derive(Default)]
    struct MockLayeredOps {
        windows: Mutex<HashMap<isize, MockLayeredWindow>>,
        calls: Mutex<Vec<MockLayeredCall>>,
    }

    impl MockLayeredOps {
        fn with_windows(entries: impl IntoIterator<Item = (isize, MockLayeredWindow)>) -> Self {
            Self {
                windows: Mutex::new(entries.into_iter().collect()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn ex_style(&self, hwnd: isize) -> Option<isize> {
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .map(|w| w.ex_style)
        }

        fn layered_attrs(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .and_then(|w| w.layered_attrs)
        }

        fn set_layered_call_count(&self) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| matches!(c, MockLayeredCall::SetLayered(..)))
                .count()
        }

        fn set_ex_style_call_count(&self) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| matches!(c, MockLayeredCall::SetExStyle(..)))
                .count()
        }

        fn set_ex_style_history(&self, hwnd: isize) -> Vec<isize> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|c| match *c {
                    MockLayeredCall::SetExStyle(h, style) if h == hwnd => Some(style),
                    _ => None,
                })
                .collect()
        }

        fn calls(&self) -> Vec<MockLayeredCall> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl LayeredWindowOps for MockLayeredOps {
        fn is_window(&self, hwnd: isize) -> bool {
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .is_some_and(|w| w.alive)
        }

        fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
            self.calls.lock().unwrap().push(MockLayeredCall::GetExStyle(hwnd));
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .filter(|w| w.alive)
                .map(|w| w.ex_style)
        }

        fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
            self.calls
                .lock()
                .unwrap()
                .push(MockLayeredCall::SetExStyle(hwnd, ex_style));
            let mut map = self.windows.lock().unwrap();
            let Some(win) = map.get_mut(&hwnd).filter(|w| w.alive) else {
                return false;
            };
            if win.fail_set_ex_style {
                return false;
            }
            win.ex_style = ex_style;
            true
        }

        fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
            self.calls
                .lock()
                .unwrap()
                .push(MockLayeredCall::GetLayered(hwnd));
            self.windows
                .lock()
                .unwrap()
                .get(&hwnd)
                .filter(|w| w.alive)
                .and_then(|w| w.layered_attrs)
        }

        fn set_layered_attributes(
            &self,
            hwnd: isize,
            color_key: u32,
            alpha: u8,
            flags: u32,
        ) -> bool {
            self.calls.lock().unwrap().push(MockLayeredCall::SetLayered(
                hwnd, color_key, alpha, flags,
            ));
            let mut map = self.windows.lock().unwrap();
            let Some(win) = map.get_mut(&hwnd).filter(|w| w.alive) else {
                return false;
            };
            if win.fail_set_layered {
                return false;
            }
            win.layered_attrs = Some(SavedLayeredAttributes {
                color_key,
                alpha,
                flags,
            });
            true
        }
    }

    struct MockMinAnimateOps {
        current: Mutex<i32>,
        set_calls: Mutex<Vec<(i32, u32)>>,
    }

    impl MockMinAnimateOps {
        fn new(initial: i32) -> Self {
            Self {
                current: Mutex::new(initial),
                set_calls: Mutex::new(Vec::new()),
            }
        }

        fn current(&self) -> i32 {
            *self.current.lock().unwrap()
        }

        fn set_calls(&self) -> Vec<(i32, u32)> {
            self.set_calls.lock().unwrap().clone()
        }
    }

    impl MinAnimateOps for MockMinAnimateOps {
        fn get_min_animate(&self) -> Option<i32> {
            Some(*self.current.lock().unwrap())
        }

        fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
            self.set_calls.lock().unwrap().push((value, update_flags));
            *self.current.lock().unwrap() = value;
            true
        }
    }

    // -----------------------------------------------------------------------
    // Existing Actor Lifecycle Tests
    // -----------------------------------------------------------------------

    #[test]
    fn genie_overlay_lifecycle_expires_after_idle_timeout_and_resets_on_reuse() {
        let t0 = Instant::now();
        let mut life = GenieOverlayLifecycle::default();
        assert!(life.can_attempt_create(t0));
        assert_eq!(life.idle_deadline(), None);
        assert!(!life.take_expired(t0));

        life.note_used(t0);
        assert_eq!(life.idle_deadline(), Some(t0 + GENIE_OVERLAY_IDLE_TIMEOUT));
        assert!(!life.take_expired(t0 + Duration::from_secs(9)));

        // Reusing refreshes the 10s idle timer from the latest animation end.
        let t_reuse = t0 + Duration::from_secs(8);
        life.note_used(t_reuse);
        assert!(!life.take_expired(t0 + Duration::from_secs(12)));
        assert!(life.take_expired(t_reuse + GENIE_OVERLAY_IDLE_TIMEOUT));
        // Once expired, deadline clears so the actor returns to blocking `rx.recv()` (0 wakeups).
        assert_eq!(life.idle_deadline(), None);
        assert!(!life.take_expired(t_reuse + GENIE_OVERLAY_IDLE_TIMEOUT + Duration::from_secs(1)));
    }

    #[test]
    fn genie_overlay_lifecycle_retries_after_failure_backoff() {
        let t0 = Instant::now();
        let mut life = GenieOverlayLifecycle::default();
        life.note_create_failed(t0);
        assert_eq!(life.idle_deadline(), None);
        assert!(!life.can_attempt_create(t0));
        assert!(!life.can_attempt_create(t0 + Duration::from_secs(29)));
        assert!(life.can_attempt_create(t0 + GENIE_OVERLAY_RETRY_BACKOFF));

        // Succeeding clears retry backoff and arms idle expiry.
        let t_ok = t0 + GENIE_OVERLAY_RETRY_BACKOFF;
        life.note_used(t_ok);
        assert!(life.can_attempt_create(t_ok));
        assert_eq!(life.idle_deadline(), Some(t_ok + GENIE_OVERLAY_IDLE_TIMEOUT));
    }

    #[test]
    fn next_actor_deadline_picks_earliest_and_returns_none_when_idle() {
        let t0 = Instant::now();
        let mut delayed: HashMap<isize, Instant> = HashMap::new();
        assert_eq!(compute_next_actor_deadline(&delayed, None), None);

        let overlay_due = t0 + GENIE_OVERLAY_IDLE_TIMEOUT;
        assert_eq!(
            compute_next_actor_deadline(&delayed, Some(overlay_due)),
            Some(overlay_due)
        );

        let early_capture = t0 + Duration::from_millis(420);
        delayed.insert(0x1001, early_capture);
        assert_eq!(
            compute_next_actor_deadline(&delayed, Some(overlay_due)),
            Some(early_capture)
        );

        delayed.clear();
        delayed.insert(0x1002, overlay_due + Duration::from_secs(5));
        assert_eq!(
            compute_next_actor_deadline(&delayed, Some(overlay_due)),
            Some(overlay_due)
        );
    }

    // -----------------------------------------------------------------------
    // Dual-Path Routing, Path B Zero-Flash HandoffHoldFsm & Safety Guard Tests
    // -----------------------------------------------------------------------

    #[test]
    fn genie_update_layered_window_skips_set_layered_attributes_and_uses_path_b() {
        let hwnd = 0x2001_isize;
        let orig_ex_style = 0x0000_0100 | WS_EX_LAYERED_BIT;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockLayeredWindow::update_layered(0x0000_0100),
        )]));

        // Direct try_cloak must reject UpdateLayeredWindow without mutating anything.
        assert!(
            ledger.try_cloak(hwnd).is_none(),
            "UpdateLayeredWindow (WS_EX_LAYERED set + GetLayeredWindowAttributes None) must not cloak"
        );
        assert_eq!(
            ledger.ops().set_layered_call_count(),
            0,
            "SetLayeredWindowAttributes must NEVER be called on UpdateLayeredWindow"
        );
        assert_eq!(
            ledger.ops().set_ex_style_call_count(),
            0,
            "SetWindowLongPtrW(GWL_EXSTYLE) must NEVER be called on UpdateLayeredWindow"
        );

        // Minimize routing selects Path B (`PathBMinimizeImmediate`).
        let min_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
        assert_eq!(min_path.strategy(), GenieHandoffStrategy::PathBMinimizeImmediate);

        // Restore routing selects Path B (`PathBRestoreOverlapHold`).
        let restore_plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
        let driver = GenieRestoreDriver::new(restore_plan);
        assert!(driver.is_path_b());
        assert_eq!(
            driver.strategy(),
            GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default())
        );

        // Zero style or layered-attribute mutations across all probes; window style untouched.
        assert_eq!(ledger.ops().set_layered_call_count(), 0);
        assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
        assert_eq!(ledger.active_count(), 0);
    }

    #[test]
    fn genie_uipi_failure_enters_handoff_hold_and_dissolves_after_ready_signal() {
        let hwnd = 0x3001_isize;
        let orig_ex_style = 0x0004_0100_isize;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockLayeredWindow::uipi_fail_set_layered(orig_ex_style),
        )]));

        // UIPI rejects SetLayeredWindowAttributes after WS_EX_LAYERED is added -> must roll back
        // GWL_EXSTYLE cleanly and route restore into Path B `HandoffHoldFsm`.
        let restore_plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
        assert_eq!(
            ledger.ops().set_ex_style_history(hwnd),
            vec![orig_ex_style | WS_EX_LAYERED_BIT, orig_ex_style],
            "GWL_EXSTYLE must be rolled back immediately after SetLayeredWindowAttributes fails"
        );
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
        assert_eq!(ledger.active_count(), 0);

        let mut driver = GenieRestoreDriver::new(restore_plan);
        assert!(driver.is_path_b());
        assert_eq!(
            driver.strategy(),
            GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default())
        );

        // At t = 1.0 when SW_RESTORE triggers, Genie overlay MUST stay full cover (`opacity == 1.0`,
        // `HandoffPhase::Holding`) — NEVER disappearing early!
        driver.on_t1_restore_triggered();
        let fsm = driver
            .hold_fsm_mut()
            .expect("Path B restore driver must own HandoffHoldFsm");
        assert_eq!(fsm.phase(), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        // Before ready signal / after only 1 DWM flush: must keep holding at `opacity == 1.0`.
        assert_eq!(fsm.on_hold_tick(false, true, 16), HandoffPhase::Holding);
        assert_eq!(fsm.flush_count(), 1);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        // Still before ready signal and below max_hold_ms: still `opacity == 1.0`.
        assert_eq!(fsm.on_hold_tick(false, false, 24), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        // Brand-new WGC frame + DWM composition commit arrive at 28 ms: latched, but the Win11
        // DWM acrylic cover (300 ms) keeps the overlay fully opaque...
        assert_eq!(fsm.on_hold_tick(true, true, 28), HandoffPhase::Holding);
        assert!(fsm.fresh_frame_latched());
        assert_eq!(fsm.on_hold_tick(false, true, 299), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
        // ...until the cover has elapsed -> transitions to `Dissolving`.
        assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);

        // 2-frame smooth dissolve: `0.5 -> 0.0 -> Complete`.
        let (alpha_frame_1, phase_1) = fsm.advance_dissolve_frame();
        assert!((alpha_frame_1 - 0.5).abs() < 1e-6);
        assert_eq!(phase_1, HandoffPhase::Dissolving);

        let (alpha_frame_2, phase_2) = fsm.advance_dissolve_frame();
        assert!(alpha_frame_2.abs() < 1e-6);
        assert_eq!(phase_2, HandoffPhase::Complete);

        // Further advance stays terminal at `0.0 / Complete`.
        let (alpha_done, phase_done) = fsm.advance_dissolve_frame();
        assert!(alpha_done.abs() < 1e-6);
        assert_eq!(phase_done, HandoffPhase::Complete);
    }

    #[test]
    fn genie_min_animate_and_layered_token_idempotent_normal_and_emergency_restore() {
        let hwnd = 0x4001_isize;
        let orig_ex_style = 0x0000_0100_isize;

        let min_state =
            MinAnimateState::with_idle_exit_grace(MockMinAnimateOps::new(1), Duration::from_millis(10));
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockLayeredWindow::normal(orig_ex_style),
        )]));

        // --- Phase 1: Normal acquire -> cloak -> explicit restore & drop ---
        {
            let guard = min_state.acquire_with_delay(Duration::ZERO);
            assert_eq!(min_state.ops().current(), 0);
            assert!(min_state.is_suppressed());

            let plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
            assert_eq!(plan.strategy(), GenieHandoffStrategy::PathARestoreCloaked);
            let GenieRestorePlan::PathALiveCloaked { cloak_token } = plan else {
                panic!("normal window must route into Path A");
            };
            assert!(ledger.is_cloaked(hwnd));
            assert_eq!(
                ledger.ops().layered_attrs(hwnd),
                Some(SavedLayeredAttributes {
                    color_key: 0,
                    alpha: CLOAK_LAYERED_ALPHA,
                    flags: LWA_ALPHA_FLAG,
                })
            );
            assert_eq!(
                ledger.ops().ex_style(hwnd),
                Some(orig_ex_style | WS_EX_LAYERED_BIT)
            );

            cloak_token.restore();
            drop(guard);
        }

        assert_eq!(min_state.ops().current(), 1);
        assert!(!min_state.is_suppressed());
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
        assert_eq!(
            ledger.ops().layered_attrs(hwnd).map(|a| a.alpha),
            Some(255),
            "normal restore must write bAlpha = 255 before clearing WS_EX_LAYERED"
        );
        for &(_, flags) in &min_state.ops().set_calls() {
            assert_eq!(flags, 0, "SPI_SETANIMATION must always pass update_flags == 0");
        }

        // --- Phase 2: Emergency restore invoked TWICE for idempotency while guards live ---
        let guard2 = min_state.acquire_with_delay(Duration::from_millis(60));
        let token2 = ledger.try_cloak(hwnd).expect("second cloak must succeed");
        assert_eq!(min_state.ops().current(), 0);
        assert!(ledger.is_cloaked(hwnd));

        // 1st emergency restore: must immediately restore iMinAnimate = 1, bAlpha = 255, orig GWL_EXSTYLE.
        min_state.emergency_restore();
        ledger.emergency_restore_all();

        assert_eq!(min_state.ops().current(), 1);
        assert!(!min_state.is_suppressed());
        assert!(!min_state.has_pending_restore());
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
        assert_eq!(ledger.ops().layered_attrs(hwnd).map(|a| a.alpha), Some(255));

        let min_calls_after_first = min_state.ops().set_calls().len();
        let layered_calls_after_first = ledger.ops().calls().len();

        // 2nd emergency restore + subsequent normal drop of already-recovered tokens must be 100%
        // idempotent no-ops (zero double mutations).
        min_state.emergency_restore();
        ledger.emergency_restore_all();
        drop(token2);
        drop(guard2);

        assert_eq!(min_state.ops().current(), 1);
        assert_eq!(min_state.ops().set_calls().len(), min_calls_after_first);
        assert_eq!(ledger.ops().calls().len(), layered_calls_after_first);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
        for &(_, flags) in &min_state.ops().set_calls() {
            assert_eq!(
                flags, 0,
                "SPI_SETANIMATION must never pass SPIF_SENDCHANGE / SPIF_UPDATEINIFILE"
            );
        }
    }

    #[test]
    fn genie_path_a_normal_window_selects_live_cloaked_minimize_and_restore() {
        let hwnd = 0x5001_isize;
        let orig_ex_style = 0x0000_0300_isize;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockLayeredWindow::normal(orig_ex_style),
        )]));

        let min_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
        assert_eq!(min_path.strategy(), GenieHandoffStrategy::PathAMinimizeAtEnd);
        let GenieMinimizePath::PathALiveCloaked { cloak_token } = min_path else {
            panic!("normal window minimize must select Path A");
        };
        assert!(ledger.is_cloaked(hwnd));
        cloak_token.restore();
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));

        let restore_driver = GenieRestoreDriver::new(plan_restore_with_ledger(
            &ledger,
            hwnd,
            HandoffHoldConfig::default(),
        ));
        assert!(!restore_driver.is_path_b());
        assert_eq!(
            restore_driver.strategy(),
            GenieHandoffStrategy::PathARestoreCloaked
        );
        let GenieRestorePlan::PathALiveCloaked { cloak_token } = restore_driver.into_plan() else {
            panic!("normal window restore must select Path A");
        };
        assert!(ledger.is_cloaked(hwnd));
        drop(cloak_token);
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    }

    #[test]
    fn genie_hook_minimize_routes_to_path_b_without_cloaking_or_fresh_wgc() {
        let hwnd = 0x6001_isize;
        let orig_ex_style = 0x0000_0100_isize;
        let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
            hwnd,
            MockLayeredWindow::normal(orig_ex_style),
        )]));

        // Predicate: only explicit, non-iconic minimizes may enter Path A or attempt 80ms WGC.
        assert!(!minimize_route_allows_live_wgc(false, false));
        assert!(!minimize_route_allows_live_wgc(false, true));
        assert!(!minimize_route_allows_live_wgc(true, true));
        assert!(minimize_route_allows_live_wgc(true, false));

        // OS titlebar `_` / `Win+Down` hook (`is_explicit == false`), even if `IsIconic` is
        // transiently `false`, MUST route directly to Path B without cloaking or mutating styles.
        let hook_path = plan_minimize_with_ledger(&ledger, hwnd, false, false);
        assert_eq!(
            hook_path.strategy(),
            GenieHandoffStrategy::PathBMinimizeImmediate
        );
        assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
        assert_eq!(ledger.ops().set_layered_call_count(), 0);
        assert_eq!(ledger.active_count(), 0);

        // Already-minimized explicit request also bypasses cloaking cleanly.
        let already_min_path = plan_minimize_with_ledger(&ledger, hwnd, true, true);
        assert_eq!(
            already_min_path.strategy(),
            GenieHandoffStrategy::PathBMinimizeImmediate
        );
        assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
        assert_eq!(ledger.ops().set_layered_call_count(), 0);
        assert_eq!(ledger.active_count(), 0);

        // Positive control: explicit non-iconic minimize cloaks and selects Path A.
        let explicit_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
        assert_eq!(
            explicit_path.strategy(),
            GenieHandoffStrategy::PathAMinimizeAtEnd
        );
        assert!(ledger.is_cloaked(hwnd));
        drop(explicit_path);
        assert_eq!(ledger.active_count(), 0);
        assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    }

    #[test]
    fn genie_iconic_stub_frames_are_drained_and_rejected_in_path_a_and_path_b() {
        // 1. Lazy WGC start guard never burns its single attempt while `IsIconic`, then allows
        //    exactly one start attempt on the first `!IsIconic` VBlank tick.
        let mut slot = LiveCaptureSlot::default();
        assert!(!slot.should_start_lazy_capture(true));
        assert!(!slot.should_start_lazy_capture(true));
        assert!(slot.should_start_lazy_capture(false));
        assert!(!slot.should_start_lazy_capture(false));

        // 2. Path A live-frame guard: while `is_iconic == true`, a queued `160x28` stub frame MUST
        //    be drained/dropped (preventing 2-buffer pool stall) and rejected without running
        //    visibility probes or latching `first_visible_latched`.
        let mut latched = false;
        let mut drained = 0usize;
        let mut visible_probes = 0usize;
        let mut accepted = 0usize;

        let stub_res = poll_live_frame_with_iconic_guard(
            true,
            true,
            &mut latched,
            || {
                drained += 1;
                Some((160u32, 28u32, false))
            },
            |_| {
                visible_probes += 1;
                true
            },
            |frame| {
                accepted += 1;
                Some(frame)
            },
        );
        assert!(stub_res.is_none());
        assert_eq!(drained, 1, "iconic frame must still be drained from WGC mailbox");
        assert_eq!(visible_probes, 0, "iconic stub must not trigger GPU visibility probe");
        assert_eq!(accepted, 0, "iconic stub must never overwrite Path A flying mesh");
        assert!(!latched);

        // Non-iconic blank first frame: drained + probed -> rejected, still unlatched.
        let blank_res = poll_live_frame_with_iconic_guard(
            false,
            true,
            &mut latched,
            || {
                drained += 1;
                Some((1280u32, 720u32, false))
            },
            |f| {
                visible_probes += 1;
                f.2
            },
            |frame| {
                accepted += 1;
                Some(frame)
            },
        );
        assert!(blank_res.is_none());
        assert_eq!(drained, 2);
        assert_eq!(visible_probes, 1);
        assert_eq!(accepted, 0);
        assert!(!latched);

        // Non-iconic first visible frame: probed once, latches, and hot-swaps.
        let live1 = poll_live_frame_with_iconic_guard(
            false,
            true,
            &mut latched,
            || {
                drained += 1;
                Some((1280u32, 720u32, true))
            },
            |f| {
                visible_probes += 1;
                f.2
            },
            |frame| {
                accepted += 1;
                Some(frame)
            },
        );
        assert_eq!(live1, Some((1280, 720, true)));
        assert!(latched);
        assert_eq!(visible_probes, 2);
        assert_eq!(accepted, 1);

        // Subsequent non-iconic frame after latch: bypasses visibility probe (zero staging cost!).
        let live2 = poll_live_frame_with_iconic_guard(
            false,
            true,
            &mut latched,
            || {
                drained += 1;
                Some((1280u32, 720u32, true))
            },
            |_| {
                visible_probes += 1;
                true
            },
            |frame| {
                accepted += 1;
                Some(frame)
            },
        );
        assert_eq!(live2, Some((1280, 720, true)));
        assert_eq!(visible_probes, 2, "post-latch frames must skip staging probe");
        assert_eq!(accepted, 2);

        // 3. Path B `HandoffHold` readiness guard: iconic `160x28` stub is drained yet returns
        //    `false`, keeping `HandoffHoldFsm` in `Holding` at `opacity == 1.0`; once non-iconic
        //    with visible pixels, transitions to `Dissolving` (`0.5 -> 0.0 -> Complete`).
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
        fsm.begin_hold();
        let mut pb_drained = 0usize;
        let mut pb_probes = 0usize;

        let iconic_ready = poll_fresh_visible_frame_verdict(
            true,
            0,
            || {
                pb_drained += 1;
                Some((160u32, 28u32, true, 9u64))
            },
            |f| f.3,
            |_| {
                pb_probes += 1;
                true
            },
        )
        .is_ready();
        assert!(!iconic_ready, "iconic stub must never end Path B HandoffHold");
        assert_eq!(pb_drained, 1, "iconic stub must still be drained from WGC pool");
        assert_eq!(pb_probes, 0);
        assert_eq!(fsm.on_hold_tick(iconic_ready, true, 16), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        let live_ready = poll_fresh_visible_frame_verdict(
            false,
            0,
            || {
                pb_drained += 1;
                Some((1280u32, 720u32, true, 10u64))
            },
            |f| f.3,
            |f| {
                pb_probes += 1;
                f.2
            },
        )
        .is_ready();
        assert!(live_ready);
        assert_eq!(pb_drained, 2);
        assert_eq!(pb_probes, 1);
        // Fresh visible frame at 24 ms is latched; the 300 ms acrylic cover still holds.
        assert_eq!(
            fsm.on_hold_tick(live_ready, true, 24),
            HandoffPhase::Holding
        );
        assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
        let (a1, p1) = fsm.advance_dissolve_frame();
        assert!((a1 - 0.5).abs() < 1e-6);
        assert_eq!(p1, HandoffPhase::Dissolving);
        let (a2, p2) = fsm.advance_dissolve_frame();
        assert!(a2.abs() < 1e-6);
        assert_eq!(p2, HandoffPhase::Complete);
    }

    // -----------------------------------------------------------------------
    // Path B HandoffHold: WGC frame-delta + DWM composition commit gate (Argus flicker fix)
    // -----------------------------------------------------------------------

    #[test]
    fn genie_path_b_handoff_hold_frame_seq_gate_keeps_full_cover_until_fresh_wgc_frame() {
        // Argus (elevated GPUI / DX12) expands to t = 1.0: SC_RESTORE fires underneath the opaque
        // overlay while the WGC pool still holds the pre-restore frame (seq == pre).
        let pre_restore_frame_seq = 7u64;
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
        assert_eq!(fsm.config().min_cover_ms, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS);
        assert_eq!(fsm.config().min_cover_ms, 300);
        fsm.begin_hold();
        assert_eq!(fsm.phase(), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        let probe = |frame_seq: u64, visible: bool| {
            poll_fresh_visible_frame_verdict(
                false,
                pre_restore_frame_seq,
                || Some((1280u32, 720u32, visible, frame_seq)),
                |f| f.3,
                |f| f.2,
            )
            .is_ready()
        };

        // Historical frame (frame_seq == pre_restore_frame_seq) + completed DwmFlush for every
        // tick: MUST stay Holding at opacity == 1.0 (never retreat early).
        for elapsed in [16u32, 33, 50, 66, 83, 99] {
            let wgc_new_frame = probe(pre_restore_frame_seq, true);
            assert!(!wgc_new_frame, "stale pool frame must not signal readiness at {elapsed}ms");
            assert_eq!(fsm.on_hold_tick(wgc_new_frame, true, elapsed), HandoffPhase::Holding);
            assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON, "cover must stay opaque at {elapsed}ms");
            assert!(!fsm.fresh_frame_latched());
        }

        // A brand-new but still-blank frame (swap chain not yet presented) must NOT release either.
        let blank_fresh = probe(pre_restore_frame_seq + 1, false);
        assert!(!blank_fresh);
        assert_eq!(fsm.on_hold_tick(blank_fresh, true, 104), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        // Brand-new visible frame (frame_seq > pre) observed at ~30 ms: latched, but the Win11
        // DWM HostBackdrop / Acrylic re-attach gap (~267 ms) keeps the cover at opacity 1.0.
        let fresh_visible = probe(pre_restore_frame_seq + 2, true);
        assert!(fresh_visible);
        assert_eq!(fsm.on_hold_tick(fresh_visible, true, 30), HandoffPhase::Holding);
        assert!(fsm.fresh_frame_latched());
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
        for elapsed in [120u32, 200, 266, 299] {
            assert_eq!(fsm.on_hold_tick(false, true, elapsed), HandoffPhase::Holding);
            assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON, "cover must stay opaque at {elapsed}ms");
        }
        // >= 300 ms with the fresh frame composed -> release.
        assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

        // 2-frame (32ms) linear dissolve: 1.0 -> 0.5 -> 0.0 -> Complete.
        let (a1, p1) = fsm.advance_dissolve_frame();
        assert!((a1 - 0.5).abs() < 1e-6);
        assert_eq!(p1, HandoffPhase::Dissolving);
        let (a2, p2) = fsm.advance_dissolve_frame();
        assert!(a2.abs() < 1e-6);
        assert_eq!(p2, HandoffPhase::Complete);
    }

    #[test]
    fn genie_path_b_handoff_hold_falls_back_to_max_residence_without_any_fresh_frame() {
        // Silent GDI window that never raises a fresh FrameArrived: hold the full acrylic cover
        // and then the fallback residence (never the old 2-flush / 48ms early retreat), then
        // dissolve at effective_max_hold_ms().
        let cfg = HandoffHoldConfig::default();
        let cap = cfg.effective_max_hold_ms();
        assert!(cap >= cfg.min_cover_ms);
        let mut fsm = HandoffHoldFsm::new(cfg);
        fsm.begin_hold();
        let mut elapsed = 0u32;
        while elapsed < cap {
            elapsed += 16;
            let tick = elapsed.min(cap);
            let phase = fsm.on_hold_tick(false, true, tick);
            assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
            if tick < cap {
                assert_eq!(phase, HandoffPhase::Holding, "must keep cover at {tick}ms");
            } else {
                assert_eq!(phase, HandoffPhase::Dissolving);
            }
        }
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::MaxHoldElapsed);
        assert!(fsm.flush_count() >= 6, "flush count alone must never release the hold");
        assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
        assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
    }

    /// The Path B live hot-swap helper leases EVERY non-iconic frame to the sheet (so the user
    /// sees live window content over the opaque underlay) while readiness still requires a
    /// brand-new, visible frame — both callbacks observe the same drained frame.
    #[test]
    fn genie_path_b_live_lease_streams_every_frame_but_only_fresh_visible_is_ready() {
        let pre = 5u64;
        // No frame in the pool.
        let (upd, verdict) = poll_fresh_visible_frame_lease(
            false,
            pre,
            || Option::<(u64, bool)>::None,
            |f| f.0,
            |f| f.1,
            Some,
        );
        assert!(upd.is_none());
        assert_eq!(verdict, HandoffFrameVerdict::NoFrame);

        // Iconic stub: drained + rejected, never leased.
        let (upd, verdict) = poll_fresh_visible_frame_lease(
            true,
            pre,
            || Some((9u64, true)),
            |f| f.0,
            |f| f.1,
            Some,
        );
        assert!(upd.is_none());
        assert_eq!(verdict, HandoffFrameVerdict::IconicStub);

        // Historical frame (seq <= pre): leased for display, NOT ready.
        let (upd, verdict) = poll_fresh_visible_frame_lease(
            false,
            pre,
            || Some((5u64, true)),
            |f| f.0,
            |f| f.1,
            Some,
        );
        assert_eq!(upd, Some((5u64, true)));
        assert_eq!(verdict, HandoffFrameVerdict::HistoricalFrame);

        // Brand-new but blank: leased, NOT ready.
        let (upd, verdict) = poll_fresh_visible_frame_lease(
            false,
            pre,
            || Some((6u64, false)),
            |f| f.0,
            |f| f.1,
            Some,
        );
        assert_eq!(upd, Some((6u64, false)));
        assert_eq!(verdict, HandoffFrameVerdict::BlankFreshFrame);

        // Brand-new + visible: leased AND ready.
        let (upd, verdict) = poll_fresh_visible_frame_lease(
            false,
            pre,
            || Some((7u64, true)),
            |f| f.0,
            |f| f.1,
            Some,
        );
        assert_eq!(upd, Some((7u64, true)));
        assert_eq!(verdict, HandoffFrameVerdict::FreshVisible);
        assert!(verdict.is_ready());
    }

    #[test]
    fn genie_path_b_probe_verdicts_classify_stale_iconic_blank_and_fresh_frames() {
        let pre = 5u64;
        let verdict = |is_iconic: bool, frame: Option<(u32, u32, bool, u64)>| {
            poll_fresh_visible_frame_verdict(
                is_iconic,
                pre,
                || frame,
                |f| f.3,
                |f| f.2,
            )
        };
        assert_eq!(verdict(false, None), HandoffFrameVerdict::NoFrame);
        assert_eq!(
            verdict(true, Some((160, 28, true, 9))),
            HandoffFrameVerdict::IconicStub
        );
        assert_eq!(
            verdict(false, Some((1280, 720, true, 4))),
            HandoffFrameVerdict::HistoricalFrame,
            "frame_seq < pre is historical"
        );
        assert_eq!(
            verdict(false, Some((1280, 720, true, pre))),
            HandoffFrameVerdict::HistoricalFrame,
            "frame_seq == pre is historical"
        );
        assert_eq!(
            verdict(false, Some((1280, 720, false, pre + 1))),
            HandoffFrameVerdict::BlankFreshFrame
        );
        assert_eq!(
            verdict(false, Some((1280, 720, true, pre + 1))),
            HandoffFrameVerdict::FreshVisible
        );

        // With no capture before the restore (pre == 0) every delivered frame is brand-new.
        assert_eq!(
            poll_fresh_visible_frame_verdict(false, 0, || Some((800u32, 600u32, true, 1u64)), |f| f.3, |f| f.2),
            HandoffFrameVerdict::FreshVisible
        );
        // Every frame is drained exactly once (WGC 2-buffer pool never stalls).
        let mut drains = 0usize;
        let _ = poll_fresh_visible_frame_verdict(false, pre, || { drains += 1; Some((1u32, 1u32, true, 1u64)) }, |f| f.3, |f| f.2);
        assert_eq!(drains, 1);
    }
}
