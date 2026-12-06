//! Path A/B live-handoff state machine, callbacks, and reversible Genie session controller trait.

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D};

use super::geometry::GenieRect;

/// Phase of the Path B zero-flash restore overlap hold state machine ([`HandoffHoldFsm`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffPhase {
    /// Expanding/animating toward `t = 1.0`.
    Animating,
    /// Holding full `opacity == 1.0` cover at `t = 1.0` after `SC_RESTORE` for at least
    /// `min_cover_ms` (`300 ms`, the Win11 DWM acrylic re-attach gap) AND until WGC delivers a
    /// **brand-new** visible frame (`frame_seq > pre_restore_frame_seq`) that a subsequent
    /// `DwmFlush()` has composed — or `effective_max_hold_ms()` is reached.
    Holding,
    /// Smoothly fading overlay opacity `1.0 -> 0.0` across `dissolve_frames` VBlanks.
    Dissolving,
    /// Handoff finished (`opacity == 0.0`); caller may hide the overlay HWND.
    Complete,
}

/// Win11 DWM needs roughly `267 ms` to re-attach a `HostBackdrop` / Acrylic brush after a
/// window leaves `IsIconic`: the first restored frame is already crisp (WGC `FrameArrived` fires
/// at `~30 ms`) but the window itself is still `~0.70` alpha, so retiring the Genie cover before
/// this deadline exposes the bare wallpaper. The hold therefore never ends before this cover.
pub const HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS: u32 = 300;

/// Configuration for Path B restore zero-flash overlap hold ([`HandoffHoldFsm`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoffHoldConfig {
    /// **Minimum** wall-clock duration in milliseconds to keep `opacity == 1.0` cover after
    /// `SC_RESTORE`, regardless of how early a brand-new WGC frame arrives. Defaults to
    /// [`HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS`] (`300 ms`), spanning the Win11 DWM `~267 ms`
    /// `HostBackdrop` / Acrylic re-attach gap with margin.
    pub min_cover_ms: u32,
    /// **Maximum** wall-clock duration in milliseconds to hold `opacity == 1.0` cover when no
    /// brand-new WGC frame ever proves the restored window has painted (silent GDI / headless
    /// window). Must be `>= min_cover_ms`; defaults to `450`.
    pub max_hold_ms: u32,
    /// Number of frames used to linearly dissolve opacity from `1.0 -> 0.0` (default: `2`, ~32ms).
    pub dissolve_frames: u32,
}

impl Default for HandoffHoldConfig {
    fn default() -> Self {
        Self {
            min_cover_ms: HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS,
            max_hold_ms: 450,
            dissolve_frames: 2,
        }
    }
}

impl HandoffHoldConfig {
    /// Effective release deadline: `max(min_cover_ms, max_hold_ms)` so a mis-ordered custom
    /// config can never cut the acrylic cover short.
    #[inline]
    pub fn effective_max_hold_ms(&self) -> u32 {
        self.max_hold_ms.max(self.min_cover_ms)
    }
}

/// Why a [`HandoffHoldFsm`] left [`HandoffPhase::Holding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffReleaseReason {
    /// Never released (still holding or never began holding).
    None,
    /// A brand-new WGC frame arrived **and** a subsequent `DwmFlush()` composed it, so the real
    /// window is proven solid underneath the overlay.
    FreshFrameComposed,
    /// `max_hold_ms` elapsed without any brand-new WGC frame (silent GDI / headless window).
    MaxHoldElapsed,
}

/// Deterministic, unit-testable state machine governing Path B zero-flash overlap hold & dissolve.
///
/// Guarantees that at `t = 1.0` when `SC_RESTORE` fires, the Genie overlay stays opaque
/// (`opacity == 1.0`, `phase == HandoffPhase::Holding`) for **at least** `min_cover_ms`
/// (`300 ms`, spanning the Win11 DWM `HostBackdrop` / Acrylic re-attach gap) **and** until the
/// restoring target window has painted a brand-new live frame composed by DWM — i.e. the release
/// instant is `max(first fresh WGC frame composed, min_cover_ms)`. Only then does it dissolve
/// smoothly across `dissolve_frames`.
///
/// **Real-window-ready gate (WGC frame delta + DWM composition commit + acrylic cover):**
/// - `FreshFrameComposed` requires `fresh_frame_latched && dwm_flushed && elapsed_ms >= min_cover_ms`.
///   An early frame at `t = 30 ms` (Argus-admin) therefore still holds full opacity until `300 ms`.
/// - `MaxHoldElapsed` fires at `effective_max_hold_ms()` when no brand-new frame ever arrives.
/// - Historical frames already sitting in the WGC frame pool (`frame_seq <=
///   pre_restore_frame_seq`) MUST be filtered by the probe and never reach this FSM as `true`.
/// - A bare `DwmFlush()` count is **never** a release trigger: a restored GPU swap-chain window
///   (elevated GPUI / Chromium / WPF) is still transparent for several VBlanks after leaving
///   `IsIconic`, so only a brand-new frame proves the real window painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandoffHoldFsm {
    config: HandoffHoldConfig,
    phase: HandoffPhase,
    opacity: f32,
    flush_count: u32,
    elapsed_ms: u32,
    dissolve_step: u32,
    fresh_frame_latched: bool,
    release_reason: HandoffReleaseReason,
}

impl HandoffHoldFsm {
    /// Constructs a new FSM starting in [`HandoffPhase::Animating`] with `opacity = 1.0`.
    #[inline]
    pub fn new(config: HandoffHoldConfig) -> Self {
        Self {
            config,
            phase: HandoffPhase::Animating,
            opacity: 1.0,
            flush_count: 0,
            elapsed_ms: 0,
            dissolve_step: 0,
            fresh_frame_latched: false,
            release_reason: HandoffReleaseReason::None,
        }
    }

    /// Returns the configuration backing this state machine.
    #[inline]
    pub fn config(&self) -> HandoffHoldConfig {
        self.config
    }

    /// Transitions into [`HandoffPhase::Holding`] at `t = 1.0` when `SC_RESTORE` is triggered,
    /// pinning `opacity = 1.0` and resetting hold/dissolve counters.
    #[inline]
    pub fn begin_hold(&mut self) {
        self.phase = HandoffPhase::Holding;
        self.opacity = 1.0;
        self.flush_count = 0;
        self.elapsed_ms = 0;
        self.dissolve_step = 0;
        self.fresh_frame_latched = false;
        self.release_reason = HandoffReleaseReason::None;
    }

    /// Current handoff phase.
    #[inline]
    pub fn phase(&self) -> HandoffPhase {
        self.phase
    }

    /// Current overlay opacity (`1.0` on `begin_hold()` and throughout [`HandoffPhase::Holding`]).
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Count of completed `DwmFlush()` ticks observed since [`Self::begin_hold`]. Diagnostic
    /// only: it never releases the hold on its own.
    #[inline]
    pub fn flush_count(&self) -> u32 {
        self.flush_count
    }

    /// Elapsed milliseconds recorded on the latest [`Self::on_hold_tick`].
    #[inline]
    pub fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }

    /// `true` once at least one brand-new WGC frame (`frame_seq > pre_restore_frame_seq`) has
    /// been observed since [`Self::begin_hold`].
    #[inline]
    pub fn fresh_frame_latched(&self) -> bool {
        self.fresh_frame_latched
    }

    /// `true` when the mandatory Win11 DWM acrylic cover window has fully elapsed.
    #[inline]
    pub fn min_cover_elapsed(&self) -> bool {
        self.elapsed_ms >= self.config.min_cover_ms
    }

    /// Pure release predicate shared by [`Self::on_hold_tick`] and unit tests:
    /// `max(fresh frame composed, min_cover_ms)`, capped by `effective_max_hold_ms()`.
    #[inline]
    pub fn release_reason_for(
        &self,
        fresh_frame_latched: bool,
        dwm_flushed: bool,
        elapsed_ms: u32,
    ) -> HandoffReleaseReason {
        if fresh_frame_latched && dwm_flushed && elapsed_ms >= self.config.min_cover_ms {
            HandoffReleaseReason::FreshFrameComposed
        } else if elapsed_ms >= self.config.effective_max_hold_ms() {
            HandoffReleaseReason::MaxHoldElapsed
        } else {
            HandoffReleaseReason::None
        }
    }

    /// Why the hold was (or will be) released; `None` while still holding.
    #[inline]
    pub fn release_reason(&self) -> HandoffReleaseReason {
        self.release_reason
    }

    /// Advances one hold tick while in [`HandoffPhase::Holding`].
    ///
    /// * `wgc_new_frame_arrived` — the probe drained a **brand-new** WGC frame with visible
    ///   content (`frame_seq > pre_restore_frame_seq`). Latched until release.
    /// * `dwm_flushed` — this tick completed a `DwmFlush()` **after** the probe observed the frame.
    /// * `elapsed_ms` — wall-clock milliseconds since `begin_hold()`.
    ///
    /// Keeps `opacity == 1.0` while holding and transitions to [`HandoffPhase::Dissolving`] only
    /// when `(fresh_frame_latched && dwm_flushed && elapsed_ms >= min_cover_ms)` — i.e.
    /// `max(等到首帧新 WGC 帧, 300 ms)` — or when `effective_max_hold_ms()` elapses without any
    /// fresh frame.
    pub fn on_hold_tick(
        &mut self,
        wgc_new_frame_arrived: bool,
        dwm_flushed: bool,
        elapsed_ms: u32,
    ) -> HandoffPhase {
        if self.phase != HandoffPhase::Holding {
            return self.phase;
        }
        if dwm_flushed {
            self.flush_count = self.flush_count.saturating_add(1);
        }
        self.elapsed_ms = elapsed_ms;
        self.opacity = 1.0;
        self.fresh_frame_latched |= wgc_new_frame_arrived;

        self.release_reason =
            self.release_reason_for(self.fresh_frame_latched, dwm_flushed, elapsed_ms);
        if self.release_reason == HandoffReleaseReason::None {
            return self.phase;
        }
        self.phase = HandoffPhase::Dissolving;
        self.dissolve_step = 0;
        self.phase
    }

    /// Advances one frame of the linear dissolve fade from `1.0 -> 0.0` across
    /// `config.dissolve_frames`.
    ///
    /// For the default `2` frames:
    /// - Frame 1 returns `(0.5, HandoffPhase::Dissolving)`
    /// - Frame 2 returns `(0.0, HandoffPhase::Complete)`
    pub fn advance_dissolve_frame(&mut self) -> (f32, HandoffPhase) {
        match self.phase {
            HandoffPhase::Complete => {
                self.opacity = 0.0;
                (0.0, HandoffPhase::Complete)
            }
            HandoffPhase::Dissolving => {
                if self.config.dissolve_frames == 0 {
                    self.opacity = 0.0;
                    self.phase = HandoffPhase::Complete;
                    return (0.0, HandoffPhase::Complete);
                }
                self.dissolve_step = self.dissolve_step.saturating_add(1);
                if self.dissolve_step >= self.config.dissolve_frames {
                    self.opacity = 0.0;
                    self.phase = HandoffPhase::Complete;
                } else {
                    let frac = self.dissolve_step as f32 / self.config.dissolve_frames as f32;
                    self.opacity = (1.0 - frac).clamp(0.0, 1.0);
                }
                (self.opacity, self.phase)
            }
            HandoffPhase::Animating | HandoffPhase::Holding => (self.opacity, self.phase),
        }
    }
}

/// Dual-path live-handoff strategy for [`super::GpuGenieOverlay::play_animation_with_handoff`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieHandoffStrategy {
    /// Minimize Path A: real window is already cloaked (`LWA_ALPHA = 1`) before `t = 0`.
    /// Polls live WGC texture every VBlank during `t = 0..1.0`. At `t = 1.0`, invokes
    /// `on_end_handoff` (which sends `SC_MINIMIZE` under `MinAnimateSuppressor`, waits
    /// for `IsIconic`, restores `LayeredRestoreToken`, closes WGC), then hides overlay.
    PathAMinimizeAtEnd,
    /// Restore Path A: starts immediately at `t = 0` with cached texture, presents frame 0,
    /// invokes `on_after_frame0` (cloaks `LWA_ALPHA = 1`, restores window out of `IsIconic`
    /// under `MinAnimateSuppressor`, starts WGC live stream), hot-swaps live WGC textures
    /// mid-flight. At `t = 1.0`, renders final frame, invokes `on_end_handoff` (restores
    /// `LayeredRestoreToken` to 255 + original `GWL_EXSTYLE`, calls `SetForegroundWindow`),
    /// calls `DwmFlush()`, then hides overlay.
    PathARestoreCloaked,
    /// Minimize Path B: presents frame 0 with freshest captured frame, waits 1 VBlank,
    /// invokes `on_after_frame0` (minimizes under `MinAnimateSuppressor`), animates to Dock.
    PathBMinimizeImmediate,
    /// Restore Path B (UIPI / `UpdateLayeredWindow` zero-flash Overlap Hold):
    /// Keeps Genie overlay `HWND_TOPMOST` (or right under `dock_hwnd` / above target)
    /// expanding to `t = 1.0` covering target rect 100% with `opacity == 1.0`.
    /// Never hides immediately at `t = 1.0`: enters [`HandoffHoldFsm`], invokes
    /// `on_end_handoff` (records `pre_restore_frame_seq`, triggers `SC_RESTORE` under
    /// `MinAnimateSuppressor` + attaches WGC probe) while holding `opacity == 1.0` and
    /// `HWND_TOPMOST`; each tick probes `poll_handoff_ready` **first** and then `DwmFlush()` so a
    /// brand-new WGC frame is guaranteed to be composed by DWM before the overlay fades. The
    /// hold ends only on a brand-new frame + `DwmFlush()` **and** `>= min_cover_ms` (`300 ms`,
    /// spanning the Win11 DWM `HostBackdrop` / Acrylic re-attach gap), or at
    /// `effective_max_hold_ms()` — never on a bare flush count — then renders `dissolve_frames`
    /// (2 frames, ~32ms) linearly fading `opacity` from `1.0 -> 0.0`, and hides overlay. While
    /// holding, live WGC frames are composited over an opaque underlay (the pre-minimize
    /// snapshot) so a `~0.70`-alpha acrylic window never shows bare wallpaper through the cover.
    PathBRestoreOverlapHold(HandoffHoldConfig),
}

impl GenieHandoffStrategy {
    /// Returns `true` for restore/unhide strategies (expanding from Dock icon out to `win`).
    #[inline]
    pub const fn is_reverse(self) -> bool {
        matches!(
            self,
            Self::PathARestoreCloaked | Self::PathBRestoreOverlapHold(_)
        )
    }
}

/// Live GPU texture frame returned by `GenieAnimationCallbacks::on_poll_live_frame`.
pub struct LiveTextureUpdate {
    /// Source D3D11 texture on the Genie overlay's [`ID3D11Device`] (e.g., from WGC).
    pub texture: ID3D11Texture2D,
    /// Optional `(x, y, width, height)` visible crop rect stripping Win11 invisible resize borders.
    pub crop: Option<(u32, u32, u32, u32)>,
}

/// One-shot handoff callback receiving the Genie overlay's D3D11 device.
pub type GenieHandoffCallback<'a> = Box<dyn FnOnce(&ID3D11Device) + 'a>;

/// Per-frame live WGC GPU texture polling callback.
pub type GenieLiveFramePoll<'a> =
    &'a mut dyn FnMut(&ID3D11Device, &ID3D11DeviceContext) -> Option<LiveTextureUpdate>;

/// Per-`DwmFlush` readiness probe callback used during Path B overlap hold.
pub type GenieHandoffReadyPoll<'a> =
    &'a mut dyn FnMut(&ID3D11Device, &ID3D11DeviceContext) -> bool;

/// Callback bundle driving per-VBlank live WGC texture hot-swaps and OS window handoffs.
#[derive(Default)]
pub struct GenieAnimationCallbacks<'a> {
    /// Invoked right after Frame 0 is presented & committed (after 1 VBlank/DWM flush for
    /// [`GenieHandoffStrategy::PathBMinimizeImmediate`]). Receives `&ID3D11Device` so callers can
    /// start zero-copy `LiveWindowCapture` on the exact Genie D3D11 device.
    pub on_after_frame0: Option<GenieHandoffCallback<'a>>,
    /// Polled on every frame to hot-swap a newly arrived live WGC GPU texture into the Genie sheet.
    pub on_poll_live_frame: Option<GenieLiveFramePoll<'a>>,
    /// Invoked at `t = 1.0` after the final frame is presented to complete the OS handoff.
    pub on_end_handoff: Option<GenieHandoffCallback<'a>>,
    /// Polled during [`GenieHandoffStrategy::PathBRestoreOverlapHold`] hold ticks to detect when
    /// WGC has received a **brand-new** (`frame_seq > pre_restore_frame_seq`) non-empty visible
    /// frame from the restored target window. Historical frames already parked in the WGC frame
    /// pool before the restore MUST return `false`: they do not prove the real window painted.
    pub poll_handoff_ready: Option<GenieHandoffReadyPoll<'a>>,
}

/// Per-VBlank instruction returned by [`GenieSessionController::tick`] for a reversible session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GenieSessionStep {
    /// Advance the sheet to normalized progress `u` (`0.0` = full window, `1.0` = Dock slot).
    Render { u: f32, opacity: f32 },
    /// Hold the full-window (`u = 0`) opaque cover at `opacity` over the live underlay for one tick.
    Hold { opacity: f32 },
    /// Session complete: hide the overlay and release GPU buffers.
    Finish,
}

/// Timing facts handed to [`GenieSessionController::tick`] each VBlank.
#[derive(Debug, Clone, Copy)]
pub struct GenieSessionFrame {
    pub now: std::time::Instant,
    /// Whether the previous tick's `DwmFlush()` composed (false before the first hold flush).
    pub dwm_flushed: bool,
}

/// Reversible Genie session driver: the compositor owns pacing, presentation and the overlay
/// lifetime while the controller owns the normalized progress scalar `u`, live texture
/// hot-swaps and every Win32 side effect (exactly-once, generation-tagged).
pub trait GenieSessionController {
    /// Normalized progress rendered as Frame 0 (`0.0` = full window, `1.0` = Dock slot).
    fn initial_u(&self) -> f32;
    /// `true` when the real window must be hidden only after Frame 0 has been on screen for one
    /// VBlank (Path B minimize).
    fn waits_vblank_after_frame0(&self) -> bool {
        false
    }
    /// Invoked right after Frame 0 is presented & committed (plus one VBlank when requested).
    fn on_after_frame0(&mut self, dev: &ID3D11Device);
    /// Polled every frame for a live WGC texture hot-swap into the sheet.
    fn poll_live_frame(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate>;
    /// Per-VBlank controller tick: integrate the FSM, run Win32 commits, decide the next step.
    fn tick(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        frame: GenieSessionFrame,
    ) -> GenieSessionStep;
    /// Optional live Dock slot rect (the fisheye-magnified slot may have moved since Frame 0).
    fn dock_slot(&self) -> Option<GenieRect> {
        None
    }
}
