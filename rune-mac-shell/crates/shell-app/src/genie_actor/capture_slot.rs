use std::cell::RefCell;

use shell_compositor::LiveTextureUpdate;
use shell_win32::is_window_minimized;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};

use crate::os_services::live_window_capture::{
    AcquiredWgcFrame, LiveWindowCapture, PendingLiveWindowCapture, check_frame_has_visible_content,
};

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
pub(super) fn poll_live_frame_with_iconic_guard<F, T>(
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
pub(super) enum HandoffFrameVerdict {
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
    pub(super) const fn is_ready(self) -> bool {
        matches!(self, Self::FreshVisible)
    }
}

/// Pure Path B `HandoffHold` readiness probe shared by
/// [`LiveCaptureSlot::poll_visible_ready`] and deterministic unit tests.
///
/// Always drains any queued frame so WGC's 2-buffer pool never stalls, and returns
/// [`HandoffFrameVerdict::FreshVisible`] **only** when the target is non-iconic AND the frame is
/// brand-new (`frame_seq > pre_restore_frame_seq`) AND it carries visible content.
#[cfg(test)]
pub(super) fn poll_fresh_visible_frame_verdict<F>(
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
pub(super) fn poll_fresh_visible_frame_lease<F, T>(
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

/// Non-blockingly advances or launches lazy WGC capture on the OS MTA thread pool (strictly once
/// per slot, and only once `hwnd` is non-iconic so WGC never binds to a minimized window).
pub(super) fn ensure_lazy_wgc_capture_async(
    capture_slot: &RefCell<LiveCaptureSlot>,
    hwnd: isize,
    dev: &ID3D11Device,
    log_label: &'static str,
) {
    let mut slot = capture_slot.borrow_mut();
    slot.poll_pending_capture(hwnd, log_label);
    if slot.should_start_lazy_capture(is_window_minimized(hwnd)) {
        slot.set_pending_start(LiveWindowCapture::start_async(hwnd, Some(dev)));
    }
}

/// Starts or polls the Path B WGC probe asynchronously on this tick (strictly once per slot, and
/// only once `hwnd` is non-iconic so WGC never binds to a minimized window). Failures are logged
/// and leave the `HandoffHold` on its `max_hold_ms` fallback residence.
pub(super) fn ensure_path_b_wgc_probe(
    capture_slot: &RefCell<LiveCaptureSlot>,
    hwnd: isize,
    dev: &ID3D11Device,
) {
    ensure_lazy_wgc_capture_async(capture_slot, hwnd, dev, "Genie Path B restore WGC probe");
}

/// Owns an optional active [`LiveWindowCapture`], an optional in-flight async MTA startup handle,
/// and the most recently leased [`AcquiredWgcFrame`].
///
/// Keeping `last_frame` alive across `GpuGenieOverlay::update_texture_from_d3d11` prevents WGC from
/// recycling the underlying `ID3D11Texture2D` before `CopySubresourceRegion` runs, while dropping
/// `last_frame` at the start of the next poll (and strictly before `capture.close()`) guarantees
/// WGC's 2-buffer pool never stalls or leaks.
#[derive(Default)]
pub(super) struct LiveCaptureSlot {
    last_frame: Option<AcquiredWgcFrame>,
    pub(super) capture: Option<LiveWindowCapture>,
    pending_start: Option<PendingLiveWindowCapture>,
    first_visible_latched: bool,
    start_attempted: bool,
    /// Verdict latch of the frame drained by the latest
    /// [`LiveCaptureSlot::poll_live_update_for_handoff`] (`true` only for `FreshVisible`);
    /// consumed by [`LiveCaptureSlot::take_handoff_ready`] on the same hold tick.
    last_handoff_ready: bool,
}

impl LiveCaptureSlot {
    pub(super) fn set_capture(&mut self, capture: LiveWindowCapture) {
        self.close();
        self.capture = Some(capture);
        self.first_visible_latched = false;
        self.start_attempted = true;
    }

    pub(super) fn set_pending_start(&mut self, pending: PendingLiveWindowCapture) {
        self.pending_start = Some(pending);
        self.start_attempted = true;
    }

    pub(super) fn poll_pending_capture(&mut self, hwnd: isize, log_label: &'static str) {
        let result = match self.pending_start.as_ref() {
            Some(pending) => pending.try_take(),
            None => return,
        };
        let Some(res) = result else {
            return;
        };
        self.pending_start = None;
        match res {
            Ok(cap) => self.set_capture(cap),
            Err(err) => {
                eprintln!("[shell-app] {log_label} unavailable for 0x{hwnd:X}: {err}");
            }
        }
    }

    /// Pure latch deciding whether the caller should invoke `LiveWindowCapture::start_async` on
    /// this tick (strictly once, and ONLY once `!is_iconic` so WGC never binds to a minimized
    /// window).
    pub(super) fn should_start_lazy_capture(&mut self, is_iconic: bool) -> bool {
        if self.capture.is_some()
            || self.pending_start.is_some()
            || self.start_attempted
            || is_iconic
        {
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
    pub(super) fn poll_live_update(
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
    #[cfg(test)]
    #[allow(dead_code)]
    pub(super) fn poll_visible_ready(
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
    /// `poll_handoff_ready` call. Once `needs_handoff_readback` becomes `false` (fresh frame
    /// already latched by `HandoffHoldFsm`), skips `check_frame_has_visible_content` to avoid
    /// redundant GPU-to-CPU `Map(D3D11_MAP_READ)` stalls during hold/dissolve frames.
    pub(super) fn poll_live_update_for_handoff(
        &mut self,
        hwnd: isize,
        pre_restore_frame_seq: u64,
        needs_handoff_readback: bool,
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
                if !needs_handoff_readback {
                    return true;
                }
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
    pub(super) fn take_handoff_ready(&mut self) -> bool {
        std::mem::take(&mut self.last_handoff_ready)
    }

    pub(super) fn close(&mut self) {
        self.last_frame = None;
        self.pending_start = None;
        self.first_visible_latched = false;
        self.start_attempted = false;
        self.last_handoff_ready = false;
        if let Some(mut cap) = self.capture.take() {
            cap.close();
        }
    }

    /// Drains any leased frame immediately and offloads WinRT `GraphicsCaptureSession::Close` /
    /// `Direct3D11CaptureFramePool::Close` teardown onto the MTA pool so restore handoff never
    /// hitches on the animation compositor thread.
    pub(super) fn close_async(&mut self) {
        self.last_frame = None;
        if let Some(pending) = self.pending_start.take()
            && let Some(Ok(cap)) = pending.try_take()
        {
            cap.close_async();
        }
        self.first_visible_latched = false;
        self.start_attempted = false;
        self.last_handoff_ready = false;
        if let Some(cap) = self.capture.take() {
            cap.close_async();
        }
    }
}

impl Drop for LiveCaptureSlot {
    fn drop(&mut self) {
        self.close();
    }
}
