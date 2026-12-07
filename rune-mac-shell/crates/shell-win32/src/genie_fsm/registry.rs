use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::focus_clock::FocusIntentClock;
use super::state_machine::{
    DOCK_CLICK_BOUNCE_FILTER_MS, GenieFlip, GeniePhase, GenieTarget, GenieTick, GenieWindowFsm,
};

/// Thread-safe map of per-HWND GenieWindowFsm shared by the UI click handler and the actor.
pub struct GenieRegistry {
    inner: Mutex<HashMap<isize, GenieWindowFsm>>,
}

impl Default for GenieRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl GenieRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<isize, GenieWindowFsm>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Read-only phase lookup (never inserts an entry).
    pub fn peek(&self, hwnd: isize) -> GeniePhase {
        self.lock()
            .get(&hwnd)
            .map_or(GeniePhase::Idle, GenieWindowFsm::phase)
    }

    #[inline]
    pub fn is_active(&self, hwnd: isize) -> bool {
        hwnd != 0 && self.peek(hwnd).is_active()
    }

    /// Runs f over the (default-inserted) FSM for hwnd.
    pub fn with<R>(&self, hwnd: isize, f: impl FnOnce(&mut GenieWindowFsm) -> R) -> R {
        f(self.lock().entry(hwnd).or_default())
    }

    /// Begins a brand-new session; false when one is already live for hwnd.
    pub fn begin_session(
        &self,
        hwnd: isize,
        target: GenieTarget,
        u: f32,
        duration: Duration,
    ) -> bool {
        self.with(hwnd, |f| f.begin(target, u, duration))
    }

    /// Click reversal request: Animating flips target in place, HandoffHold collapses toward
    /// Minimized from u = 0. Idle yields None (caller falls through to the Win32 decision).
    pub fn request_flip(
        &self,
        hwnd: isize,
        flip_duration: Duration,
        dock_slot: Option<(f64, f64, f64, f64)>,
    ) -> Option<GenieFlip> {
        self.request_flip_with_focus_gen(hwnd, flip_duration, dock_slot, None)
    }

    /// Like [`Self::request_flip`], optionally attaching a fresh focus-intent generation token
    /// when a live session reverses so the actor updates focus ownership on its next frame.
    pub fn request_flip_with_focus_gen(
        &self,
        hwnd: isize,
        flip_duration: Duration,
        dock_slot: Option<(f64, f64, f64, f64)>,
        focus_gen: Option<u64>,
    ) -> Option<GenieFlip> {
        self.with(hwnd, |f| {
            f.set_dock_slot_override(dock_slot);
            let flipped = match f.phase() {
                GeniePhase::Animating { target, .. } => f.flip(target.flipped(), flip_duration),
                GeniePhase::HandoffHold { .. } => f.cancel_hold_to_minimize(flip_duration),
                GeniePhase::Idle => None,
            };
            if flipped.is_some() && focus_gen.is_some() {
                f.set_focus_gen_override(focus_gen);
            }
            flipped
        })
    }

    pub fn set_focus_gen_override(&self, hwnd: isize, focus_gen: Option<u64>) {
        self.with(hwnd, |f| f.set_focus_gen_override(focus_gen));
    }

    pub fn take_focus_gen_override(&self, hwnd: isize) -> Option<u64> {
        self.with(hwnd, GenieWindowFsm::take_focus_gen_override)
    }

    pub fn tick(&self, hwnd: isize, dt: f32) -> GenieTick {
        self.with(hwnd, |f| f.tick(dt))
    }

    pub fn enter_hold(&self, hwnd: isize) -> bool {
        self.with(hwnd, |f| f.enter_hold())
    }

    /// Settles the session iff generation is still current; returns true once the entry is Idle.
    pub fn settle_if_unchanged(&self, hwnd: isize, generation: u64, now: Instant) -> bool {
        self.with(hwnd, |f| {
            if f.is_active() && f.generation() != generation {
                return false;
            }
            f.settle(now);
            true
        })
    }

    pub fn settle(&self, hwnd: isize, now: Instant) {
        self.with(hwnd, |f| f.settle(now));
    }

    pub fn note_sc_restore_sent(&self, hwnd: isize, now: Instant) {
        self.with(hwnd, |f| f.note_sc_restore_sent(now));
    }

    pub fn take_dock_slot_override(&self, hwnd: isize) -> Option<(f64, f64, f64, f64)> {
        self.with(hwnd, GenieWindowFsm::take_dock_slot_override)
    }

    pub fn active_hwnds(&self) -> Vec<isize> {
        self.lock()
            .iter()
            .filter(|(_, f)| f.is_active())
            .map(|(&h, _)| h)
            .collect()
    }

    /// Drops Idle entries settled before now - idle_grace. Returns the number removed.
    pub fn prune(&self, now: Instant, idle_grace: Duration) -> usize {
        let mut guard = self.lock();
        let before = guard.len();
        guard.retain(|_, f| {
            if f.is_active() {
                return true;
            }
            f.settled_at()
                .is_none_or(|t| now.saturating_duration_since(t) < idle_grace)
        });
        before - guard.len()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

static GLOBAL_GENIE_REGISTRY: OnceLock<Arc<GenieRegistry>> = OnceLock::new();

/// Process-wide Genie FSM registry.
pub fn global_genie_registry() -> &'static Arc<GenieRegistry> {
    GLOBAL_GENIE_REGISTRY.get_or_init(|| Arc::new(GenieRegistry::new()))
}

/// Outcome of consulting the FSM for a Dock icon click before any Win32 probe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GenieClickIntent {
    /// No live session for any hwnd: fall through to the PointerDown Win32 decision.
    Idle,
    /// In-flight sheet reversed in place (u and speed preserved, generation bumped).
    Reversed(GenieFlip),
    /// HandoffHold cancelled: the sheet collapses toward Minimized from u = 0.
    HoldCancelled(GenieFlip),
}

impl GenieClickIntent {
    #[inline]
    pub const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }

    #[inline]
    pub const fn flip(self) -> Option<GenieFlip> {
        match self {
            Self::Idle => None,
            Self::Reversed(f) | Self::HoldCancelled(f) => Some(f),
        }
    }
}

/// Resolves a Dock icon click against the registry for the first hwnd with a live session.
/// minimize_duration / unminimize_duration select the reversal leg for the NEW direction.
pub fn resolve_dock_click_genie_intent(
    registry: &GenieRegistry,
    hwnds: &[isize],
    minimize_duration: Duration,
    unminimize_duration: Duration,
    dock_slot: Option<(f64, f64, f64, f64)>,
) -> GenieClickIntent {
    resolve_dock_click_genie_intent_inner(
        registry,
        hwnds,
        minimize_duration,
        unminimize_duration,
        dock_slot,
        None,
    )
}

/// Like [`resolve_dock_click_genie_intent`], but when a live session reverses in place it
/// advances `clock` synchronously and attaches the new focus-intent generation to the reversed
/// HWND so the Genie actor reflects the new focus ownership on its next frame.
///
/// When all `hwnds` are [`GeniePhase::Idle`], `clock` is NOT advanced (the caller's subsequent
/// action dispatch advances it instead).
pub fn resolve_dock_click_genie_intent_with_clock(
    registry: &GenieRegistry,
    hwnds: &[isize],
    minimize_duration: Duration,
    unminimize_duration: Duration,
    dock_slot: Option<(f64, f64, f64, f64)>,
    clock: &FocusIntentClock,
) -> GenieClickIntent {
    resolve_dock_click_genie_intent_inner(
        registry,
        hwnds,
        minimize_duration,
        unminimize_duration,
        dock_slot,
        Some(clock),
    )
}

fn resolve_dock_click_genie_intent_inner(
    registry: &GenieRegistry,
    hwnds: &[isize],
    minimize_duration: Duration,
    unminimize_duration: Duration,
    dock_slot: Option<(f64, f64, f64, f64)>,
    clock: Option<&FocusIntentClock>,
) -> GenieClickIntent {
    for &hwnd in hwnds {
        if hwnd == 0 {
            continue;
        }
        let phase = registry.peek(hwnd);
        let new_target = match phase {
            GeniePhase::Idle => continue,
            GeniePhase::Animating { target, .. } => target.flipped(),
            GeniePhase::HandoffHold { .. } => GenieTarget::Minimized,
        };
        let flip_duration = if new_target == GenieTarget::Minimized {
            minimize_duration
        } else {
            unminimize_duration
        };
        let flipped = registry.with(hwnd, |f| {
            f.set_dock_slot_override(dock_slot);
            let res = match f.phase() {
                GeniePhase::Animating { target, .. } => f.flip(target.flipped(), flip_duration),
                GeniePhase::HandoffHold { .. } => f.cancel_hold_to_minimize(flip_duration),
                GeniePhase::Idle => None,
            };
            if res.is_some()
                && let Some(c) = clock
            {
                f.set_focus_gen_override(Some(c.next()));
            }
            res
        });
        return match (phase, flipped) {
            (GeniePhase::HandoffHold { .. }, Some(f)) => GenieClickIntent::HoldCancelled(f),
            (_, Some(f)) => GenieClickIntent::Reversed(f),
            (_, None) => GenieClickIntent::Idle,
        };
    }
    GenieClickIntent::Idle
}

/// Filters hardware micro-switch double-click bounce (< DOCK_CLICK_BOUNCE_FILTER_MS per key).
#[derive(Debug, Default)]
pub struct GenieClickBounceFilter {
    last_accepted: HashMap<String, Instant>,
}

impl GenieClickBounceFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns false when the same key was accepted less than the bounce window ago.
    pub fn accept(&mut self, key: &str, now: Instant) -> bool {
        if let Some(last) = self.last_accepted.get(key)
            && now.saturating_duration_since(*last)
                < Duration::from_millis(DOCK_CLICK_BOUNCE_FILTER_MS)
        {
            return false;
        }
        self.last_accepted.insert(key.to_string(), now);
        true
    }

    pub fn forget(&mut self, key: &str) {
        self.last_accepted.remove(key);
    }

    pub fn prune(&mut self, now: Instant, max_age: Duration) {
        self.last_accepted
            .retain(|_, t| now.saturating_duration_since(*t) < max_age);
    }
}

static GLOBAL_GENIE_CLICK_BOUNCE_FILTER: OnceLock<Mutex<GenieClickBounceFilter>> = OnceLock::new();

fn global_genie_click_bounce_filter() -> &'static Mutex<GenieClickBounceFilter> {
    GLOBAL_GENIE_CLICK_BOUNCE_FILTER.get_or_init(|| Mutex::new(GenieClickBounceFilter::new()))
}

/// Process-wide bounce filter: false when the same Dock key was accepted < 45 ms ago.
pub fn global_genie_click_bounce_filter_accept(key: &str, now: Instant) -> bool {
    global_genie_click_bounce_filter()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .accept(key, now)
}
