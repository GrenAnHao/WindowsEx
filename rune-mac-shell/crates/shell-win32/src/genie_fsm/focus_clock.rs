use std::sync::atomic::{AtomicU64, Ordering};

/// Thread-safe monotonic focus-intent generation clock.
///
/// Every explicit user focus/switch/minimize/restore/launch intent advances the clock
/// synchronously at the instant of the user action. Concurrent Genie animations carry the token
/// captured when they were initiated (or refreshed on an in-place reversal). When an animation
/// finishes its Win32 handoff, it ALWAYS restores/uncloaks the window (never leaving an invisible
/// zombie window) yet ONLY transfers foreground focus (`SetForegroundWindow`) when its token still
/// matches [`Self::current`].
#[derive(Debug, Default)]
pub struct FocusIntentClock {
    generation: AtomicU64,
}

impl FocusIntentClock {
    /// Creates a new clock starting at generation `0` (first [`Self::next`] yields `1`).
    pub const fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
        }
    }

    /// Atomically advances the focus-intent generation and returns the new non-zero token.
    #[inline]
    pub fn next(&self) -> u64 {
        let next = self.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        if next == 0 {
            // Avoid ever handing out sentinel 0 even after 2^64 wraps.
            self.generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
        } else {
            next
        }
    }

    /// Reads the latest issued focus-intent generation without advancing it.
    #[inline]
    pub fn current(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Returns `true` iff `token` is non-zero and still matches [`Self::current`].
    #[inline]
    pub fn is_current(&self, token: u64) -> bool {
        token != 0 && self.current() == token
    }
}

static GLOBAL_FOCUS_INTENT_CLOCK: FocusIntentClock = FocusIntentClock::new();

/// Process-wide focus-intent generation clock shared across Dock, Launcher, Spotlight, and Genie.
#[inline]
pub fn global_focus_intent_clock() -> &'static FocusIntentClock {
    &GLOBAL_FOCUS_INTENT_CLOCK
}

/// Advances the global focus-intent generation synchronously at the moment of a user action.
#[inline]
pub fn next_focus_intent_gen() -> u64 {
    GLOBAL_FOCUS_INTENT_CLOCK.next()
}

/// Reads the current global focus-intent generation without advancing it.
#[inline]
pub fn current_focus_intent_gen() -> u64 {
    GLOBAL_FOCUS_INTENT_CLOCK.current()
}

/// Returns `true` iff `token` is still the latest global focus-intent generation.
#[inline]
pub fn is_focus_intent_current(token: u64) -> bool {
    GLOBAL_FOCUS_INTENT_CLOCK.is_current(token)
}
