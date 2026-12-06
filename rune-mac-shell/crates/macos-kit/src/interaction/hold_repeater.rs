use std::time::Instant;

/// Initial dwell before hold-repeat starts (`400ms`).
pub const HOLD_INITIAL_DELAY_MS: u128 = 400;
/// Stage-1 steady repeat interval (`90ms`).
pub const HOLD_REPEAT_INTERVAL_MS: u128 = 90;
/// Accumulated active hold duration required to enter Stage-2 turbo repeat (`1500ms`).
pub const HOLD_TURBO_THRESHOLD_MS: u128 = 1500;
/// Stage-2 turbo repeat interval (`35ms`).
pub const HOLD_TURBO_INTERVAL_MS: u128 = 35;

/// Accelerating press-and-hold repeater for `Stepper`, Scrollbar track paging, and spin buttons
/// (`interactions.md` §0.4):
/// - `start()` fires immediately (`true`)
/// - `400ms` initial delay -> `90ms` repeat -> `1500ms` turbo `35ms` repeat
/// - Pauses elapsed hold accumulation and firing while `!armed_inside`, resuming cleanly on re-entry.
#[derive(Clone, Debug, Default)]
pub struct HoldRepeater {
    active: bool,
    last_observed_at: Option<Instant>,
    held_active_ms: u128,
    since_last_fire_ms: u128,
    fired_post_delay: bool,
    pub armed_inside: bool,
}

impl HoldRepeater {
    /// Creates an idle hold repeater.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if a hold session is currently active (even if temporarily paused outside).
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Accumulated active milliseconds spent while `armed_inside == true`.
    #[inline]
    pub const fn held_active_ms(&self) -> u128 {
        self.held_active_ms
    }

    /// Starts hold-repeat at `Instant::now()` and immediately fires the first step (`true`).
    #[inline]
    pub fn start(&mut self) -> bool {
        self.start_at(Instant::now())
    }

    /// Deterministic variant of [`Self::start`] accepting an explicit timestamp.
    pub fn start_at(&mut self, now: Instant) -> bool {
        self.active = true;
        self.last_observed_at = Some(now);
        self.held_active_ms = 0;
        self.since_last_fire_ms = 0;
        self.fired_post_delay = false;
        self.armed_inside = true;
        true
    }

    /// Updates `armed_inside` at `Instant::now()`, pausing hold accumulation when leaving the hit zone.
    #[inline]
    pub fn set_armed_inside(&mut self, inside: bool) {
        self.set_armed_inside_at(Instant::now(), inside);
    }

    /// Deterministic variant of [`Self::set_armed_inside`] accepting an explicit timestamp.
    pub fn set_armed_inside_at(&mut self, now: Instant, inside: bool) {
        if !self.active {
            self.armed_inside = false;
            return;
        }
        if self.armed_inside
            && !inside
            && let Some(prev) = self.last_observed_at
        {
            let dt_ms = now.saturating_duration_since(prev).as_millis();
            self.held_active_ms = self.held_active_ms.saturating_add(dt_ms);
            self.since_last_fire_ms = self.since_last_fire_ms.saturating_add(dt_ms);
        }
        self.last_observed_at = Some(now);
        self.armed_inside = inside;
    }

    /// Polls at `Instant::now()`; returns `true` whenever a repeat step should fire.
    #[inline]
    pub fn tick(&mut self) -> bool {
        self.tick_at(Instant::now())
    }

    /// Deterministic variant of [`Self::tick`] accepting an explicit timestamp.
    pub fn tick_at(&mut self, now: Instant) -> bool {
        if !self.active {
            return false;
        }
        if !self.armed_inside {
            self.last_observed_at = Some(now);
            return false;
        }
        let dt_ms = self
            .last_observed_at
            .map_or(0, |prev| now.saturating_duration_since(prev).as_millis());
        self.last_observed_at = Some(now);
        self.held_active_ms = self.held_active_ms.saturating_add(dt_ms);

        if self.held_active_ms < HOLD_INITIAL_DELAY_MS {
            return false;
        }

        if !self.fired_post_delay {
            self.fired_post_delay = true;
            self.since_last_fire_ms = 0;
            return true;
        }

        self.since_last_fire_ms = self.since_last_fire_ms.saturating_add(dt_ms);
        let interval_ms = if self.held_active_ms >= HOLD_TURBO_THRESHOLD_MS {
            HOLD_TURBO_INTERVAL_MS
        } else {
            HOLD_REPEAT_INTERVAL_MS
        };
        if self.since_last_fire_ms >= interval_ms {
            self.since_last_fire_ms = 0;
            true
        } else {
            false
        }
    }

    /// Stops the hold repeater and resets all timers.
    pub fn stop(&mut self) {
        self.active = false;
        self.last_observed_at = None;
        self.held_active_ms = 0;
        self.since_last_fire_ms = 0;
        self.fired_post_delay = false;
        self.armed_inside = false;
    }
}
