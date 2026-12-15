use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_compositor::GenieRect;
use shell_win32::{
    GenieRegistry, GenieSnapshotCache, MinAnimateSuppressor, WindowAnimationStyle,
    WindowBgraSnapshot, global_genie_registry, is_valid_window_snapshot_with, minimize_window,
    next_focus_intent_gen,
};

use super::routing::{
    minimize_hwnd_group, restore_sync_with_focus_gate, run_unhide_handoff_gated,
};
use super::runtime_loop;

pub(super) const PRE_CAPTURE_THROTTLE: Duration = Duration::from_millis(2500);
pub(super) const PRE_CAPTURE_MOVE_THROTTLE: Duration = Duration::from_millis(1500);
/// Bounded command channel capacity for the concurrent Genie actor.
pub(super) const GENIE_ACTOR_CHANNEL_CAPACITY: usize = 128;
/// Cap on simultaneously queued low-priority `PreCapture` commands so rapid focus churn can never
/// saturate the command channel or displace user Dock click transitions.
pub(super) const MAX_QUEUED_PRE_CAPTURES: usize = 12;

// ---------------------------------------------------------------------------
// Actor Commands & Client Handle
// ---------------------------------------------------------------------------

pub(super) enum GenieActorCmd {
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
        focus_gen: u64,
    },
    UnhideAndFocus {
        focus_hwnd: isize,
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
        focus_gen: u64,
    },
    PruneDeadWindows,
    Shutdown,
}

/// Non-blocking cloneable client handle for queueing GPU Genie minimize/restore/unhide transitions
/// and background RAM snapshot pre-captures.
#[derive(Clone)]
pub struct GenieActorClient {
    pub(super) tx: SyncSender<GenieActorCmd>,
    pub(super) preview_cache: Arc<Mutex<GenieSnapshotCache>>,
    pub(super) animations_disabled: Arc<AtomicBool>,
    pub(super) animation_style: Arc<AtomicU8>,
    pub(super) queued_pre_captures: Arc<AtomicUsize>,
}

impl GenieActorClient {
    /// Updates the lock-free [`WindowAnimationStyle`] used by subsequent GPU animation slots.
    #[inline]
    pub fn set_animation_style(&self, style: WindowAnimationStyle) {
        self.animation_style
            .store(style.to_u8(), Ordering::Release);
    }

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

    fn try_send_pre_capture(&self, hwnd: isize, force: bool) {
        if hwnd == 0 || self.are_animations_disabled() {
            return;
        }
        let prev = self.queued_pre_captures.fetch_add(1, Ordering::AcqRel);
        if prev >= MAX_QUEUED_PRE_CAPTURES {
            self.queued_pre_captures.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        if self
            .tx
            .try_send(GenieActorCmd::PreCapture { hwnd, force })
            .is_err()
        {
            self.queued_pre_captures.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Queues a throttled non-blocking RAM pre-capture for visible window `hwnd`.
    pub fn pre_capture(&self, hwnd: isize) {
        self.try_send_pre_capture(hwnd, false);
    }

    /// Refreshes the RAM pre-capture for `hwnd` after a window move/resize (`350ms` coalesce).
    pub fn pre_capture_moved(&self, hwnd: isize) {
        self.try_send_pre_capture(hwnd, true);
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
            if primary_hwnd != 0 {
                global_genie_registry().settle(primary_hwnd, Instant::now());
            }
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
            if primary_hwnd != 0 {
                global_genie_registry().settle(primary_hwnd, Instant::now());
            }
        }
    }

    /// Queues a reverse restore Genie transition (`reverse = true`) when a real cached screenshot
    /// exists, or restores/relaunches directly (with UIPI elevated-window fallback) when uncached.
    /// Synchronously advances the global focus-intent generation for callers that did not already
    /// mint a token on the UI thread.
    pub fn restore(
        &self,
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
    ) {
        let focus_gen = next_focus_intent_gen();
        self.restore_with_focus_gen(
            hwnd,
            relaunch_path,
            icon_rect_px,
            dock_hwnd,
            duration_ms,
            reduce_motion,
            focus_gen,
        );
    }

    /// Like [`Self::restore`], carrying an explicit `focus_gen` minted at the instant of the click.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_with_focus_gen(
        &self,
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
        focus_gen: u64,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            let _min_anim = MinAnimateSuppressor::acquire();
            restore_sync_with_focus_gate(hwnd, relaunch_path.as_deref(), focus_gen);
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
            focus_gen,
        }) {
            eprintln!("[shell-app] genie restore queue busy ({err}); restoring directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            restore_sync_with_focus_gate(hwnd, fallback_relaunch.as_deref(), focus_gen);
        }
    }

    /// Queues a reverse Genie reveal animation (`reverse = true`) before unhiding a hidden app's
    /// windows and restoring Z-order / focus.
    #[allow(dead_code, clippy::too_many_arguments)]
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
        let focus_gen = next_focus_intent_gen();
        self.unhide_and_focus_with_focus_gen(
            focus_hwnd,
            unhide_hwnds,
            z_order_back_to_front,
            icon_rect_px,
            dock_hwnd,
            duration_ms,
            reduce_motion,
            focus_gen,
        );
    }

    /// Like [`Self::unhide_and_focus`], carrying an explicit `focus_gen` minted at click time.
    #[allow(clippy::too_many_arguments)]
    pub fn unhide_and_focus_with_focus_gen(
        &self,
        focus_hwnd: isize,
        unhide_hwnds: Vec<isize>,
        z_order_back_to_front: Vec<isize>,
        icon_rect_px: (f64, f64, f64, f64),
        dock_hwnd: isize,
        duration_ms: u32,
        reduce_motion: bool,
        focus_gen: u64,
    ) {
        if reduce_motion || self.are_animations_disabled() {
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff_gated(focus_hwnd, &unhide_hwnds, &z_order_back_to_front, focus_gen);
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
            focus_gen,
        }) {
            eprintln!("[shell-app] genie unhide queue busy ({err}); unhiding directly");
            let _min_anim = MinAnimateSuppressor::acquire();
            run_unhide_handoff_gated(focus_hwnd, &unhide_hwnds, &z_order_back_to_front, focus_gen);
        }
    }
}

#[inline]
pub(super) fn to_genie_rect(rect_px: (f64, f64, f64, f64)) -> GenieRect {
    GenieRect {
        x: rect_px.0,
        y: rect_px.1,
        w: rect_px.2,
        h: rect_px.3,
    }
}

#[inline]
pub(super) fn snapshot_to_genie_rect(snapshot: &WindowBgraSnapshot) -> GenieRect {
    GenieRect {
        x: f64::from(snapshot.x_px),
        y: f64::from(snapshot.y_px),
        w: f64::from(snapshot.w_px.max(1)),
        h: f64::from(snapshot.h_px.max(1)),
    }
}

/// Moves a cached snapshot rect by however much the window's normal placement changed since
/// the capture (`at_capture` -> `now`), so a sheet built from an older capture still meets the
/// window where Windows restores it instead of jumping there after the handoff.
pub(super) fn reanchor_to_placement(
    win: GenieRect,
    at_capture: Option<(i32, i32, i32, i32)>,
    now: Option<(i32, i32, i32, i32)>,
) -> GenieRect {
    let (Some(then), Some(now)) = (at_capture, now) else {
        return win;
    };
    let delta = |a: i32, b: i32| f64::from(b) - f64::from(a);
    GenieRect {
        x: win.x + delta(then.0, now.0),
        y: win.y + delta(then.1, now.1),
        w: (win.w + delta(then.2, now.2)).max(1.0),
        h: (win.h + delta(then.3, now.3)).max(1.0),
    }
}

/// Throttle verdict for a queued RAM pre-capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreCaptureGate {
    CaptureNow,
    Skip,
    /// A move/resize landed inside the throttle window: capture once it closes, so the cache
    /// always ends on the window's final geometry instead of silently keeping the old one.
    DeferUntil(Instant),
}

pub(super) fn pre_capture_gate(
    force: bool,
    last_at: Option<Instant>,
    now: Instant,
) -> PreCaptureGate {
    let throttle = if force {
        PRE_CAPTURE_MOVE_THROTTLE
    } else {
        PRE_CAPTURE_THROTTLE
    };
    match last_at {
        Some(at) if now.saturating_duration_since(at) < throttle => {
            if force {
                PreCaptureGate::DeferUntil(at + throttle)
            } else {
                PreCaptureGate::Skip
            }
        }
        _ => PreCaptureGate::CaptureNow,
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
// Actor Thread Lifecycle Guard
// ---------------------------------------------------------------------------

/// RAII thread ownership guard for the background concurrent Genie GPU animator actor.
pub struct GenieActorGuard {
    tx: SyncSender<GenieActorCmd>,
    thread: Option<JoinHandle<()>>,
}

impl GenieActorGuard {
    /// Spawns `"rune-genie-actor"` (MTA for WIC PNG disk spill, WGC live capture, and lazy shared
    /// D3D11 `GpuGenieCompositor`) with animations enabled by default and returns `(guard, client)`.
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
        let (tx, rx) = mpsc::sync_channel::<GenieActorCmd>(GENIE_ACTOR_CHANNEL_CAPACITY);
        let shared_cache = Arc::new(Mutex::new(GenieSnapshotCache::default()));
        let animation_style = Arc::new(AtomicU8::new(WindowAnimationStyle::Genie.to_u8()));
        let queued_pre_captures = Arc::new(AtomicUsize::new(0));
        let client = GenieActorClient {
            tx: tx.clone(),
            preview_cache: Arc::clone(&shared_cache),
            animations_disabled: Arc::clone(&animations_disabled),
            animation_style: Arc::clone(&animation_style),
            queued_pre_captures: Arc::clone(&queued_pre_captures),
        };
        let thread = std::thread::Builder::new()
            .name("rune-genie-actor".into())
            .spawn(move || {
                runtime_loop::ActorRuntimeState::new(
                    shared_cache,
                    animations_disabled,
                    animation_style,
                    queued_pre_captures,
                )
                .run(rx);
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
