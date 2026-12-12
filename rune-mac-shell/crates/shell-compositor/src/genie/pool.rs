//! Pure, unit-testable slot-pool & geometry helpers for multi-slot Genie composition.

use std::collections::HashMap;

use super::geometry::GenieRect;
use crate::timer::{MAX_REFRESH_PERIOD_S, MIN_REFRESH_PERIOD_S};

/// Default upper bound on concurrently animating Genie window slots.
/// Keeps VRAM, DXGI swapchains, and DirectComposition visuals strictly bounded.
pub const MAX_CONCURRENT_GENIE_SLOTS: usize = 8;

/// Default maximum number of hidden, 1x1-shrunk slot surfaces retained in the idle pool
/// for zero-allocation reuse across consecutive rapid Dock clicks.
pub(crate) const DEFAULT_IDLE_POOL_CAPACITY: usize = 4;

/// Pure error returned by [`SlotPool::acquire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotAcquireError {
    InvalidHwnd,
    CapacityReached { max_slots: usize },
}

/// Pure outcome of acquiring a slot from [`SlotPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotAcquireKind {
    /// `hwnd` already had an active slot; updated in place without consuming a new slot.
    ReusedActive,
    /// Recycled a hidden surface popped from the idle pool (zero HWND/SwapChain creation).
    ReusedIdle,
    /// Allocated a fresh surface via the caller's factory closure.
    CreatedFresh,
}

/// Generic active/idle slot registry enforcing `max_slots` concurrency, in-place reuse for
/// same-HWND re-entry, and bounded idle-surface pooling.
#[derive(Debug)]
pub(crate) struct SlotPool<T> {
    active: HashMap<isize, T>,
    idle: Vec<T>,
    max_slots: usize,
    idle_cap: usize,
}

impl<T> SlotPool<T> {
    pub(crate) fn new(max_slots: usize) -> Self {
        let clamped_max = max_slots.clamp(1, MAX_CONCURRENT_GENIE_SLOTS);
        Self {
            active: HashMap::with_capacity(clamped_max),
            idle: Vec::with_capacity(clamped_max.min(DEFAULT_IDLE_POOL_CAPACITY)),
            max_slots: clamped_max,
            idle_cap: clamped_max.min(DEFAULT_IDLE_POOL_CAPACITY),
        }
    }

    #[inline]
    pub(crate) fn max_slots(&self) -> usize {
        self.max_slots
    }

    #[inline]
    pub(crate) fn active_len(&self) -> usize {
        self.active.len()
    }

    #[inline]
    pub(crate) fn idle_len(&self) -> usize {
        self.idle.len()
    }

    #[inline]
    pub(crate) fn contains_active(&self, hwnd: isize) -> bool {
        self.active.contains_key(&hwnd)
    }

    #[inline]
    pub(crate) fn get_active(&self, hwnd: isize) -> Option<&T> {
        self.active.get(&hwnd)
    }

    #[inline]
    pub(crate) fn get_active_mut(&mut self, hwnd: isize) -> Option<&mut T> {
        self.active.get_mut(&hwnd)
    }

    #[inline]
    pub(crate) fn active_values(&self) -> impl Iterator<Item = &T> {
        self.active.values()
    }

    #[inline]
    pub(crate) fn idle_values(&self) -> impl Iterator<Item = &T> {
        self.idle.iter()
    }

    /// Ensures an active slot exists for `hwnd`:
    /// - Existing active `hwnd` -> reuses in place (`ReusedActive`).
    /// - New `hwnd` at capacity -> returns `Err(SlotAcquireError::CapacityReached)`.
    /// - Otherwise pops from `idle` (`ReusedIdle`) or calls `create` (`CreatedFresh`).
    pub(crate) fn acquire<E>(
        &mut self,
        hwnd: isize,
        create: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<(&mut T, SlotAcquireKind), std::result::Result<SlotAcquireError, E>>
    {
        if hwnd == 0 {
            return Err(Ok(SlotAcquireError::InvalidHwnd));
        }
        if self.active.contains_key(&hwnd) {
            let slot = self
                .active
                .get_mut(&hwnd)
                .expect("active key verified present");
            return Ok((slot, SlotAcquireKind::ReusedActive));
        }
        if self.active.len() >= self.max_slots {
            return Err(Ok(SlotAcquireError::CapacityReached {
                max_slots: self.max_slots,
            }));
        }
        let (surface, kind) = match self.idle.pop() {
            Some(recycled) => (recycled, SlotAcquireKind::ReusedIdle),
            None => match create() {
                Ok(fresh) => (fresh, SlotAcquireKind::CreatedFresh),
                Err(err) => return Err(Err(err)),
            },
        };
        let slot = self.active.entry(hwnd).or_insert(surface);
        Ok((slot, kind))
    }

    /// Removes `hwnd` from `active`, runs `on_release` (hide HWND / shrink buffers), and either
    /// returns it to `idle` (when below `idle_cap`) or drops it immediately.
    /// Returns `true` if `hwnd` was active.
    pub(crate) fn release(&mut self, hwnd: isize, on_release: impl FnOnce(&mut T)) -> bool {
        let Some(mut surface) = self.active.remove(&hwnd) else {
            return false;
        };
        on_release(&mut surface);
        if self.idle.len() < self.idle_cap {
            self.idle.push(surface);
        }
        true
    }

    /// Drops all pooled idle surfaces (invoking `on_drop` on each before dropping).
    pub(crate) fn drain_idle(&mut self, mut on_drop: impl FnMut(&mut T)) {
        for mut surface in self.idle.drain(..) {
            on_drop(&mut surface);
        }
    }

    /// Releases and drops every active and idle surface.
    pub(crate) fn drain_all(&mut self, mut on_drop: impl FnMut(&mut T)) {
        for (_, mut surface) in self.active.drain() {
            on_drop(&mut surface);
        }
        for mut surface in self.idle.drain(..) {
            on_drop(&mut surface);
        }
    }
}

/// Computes the padded overlay bounding box `(x, y, width, height)` in screen pixels covering
/// both `win` and `icon` with an 8px antialiasing margin and minimum 8x8 DXGI swapchain extent.
#[inline]
pub(crate) fn compute_slot_area(win: GenieRect, icon: GenieRect) -> (i32, i32, u32, u32) {
    let area = win.union(&icon).grow(8.0);
    let ox = area.x.floor() as i32;
    let oy = area.y.floor() as i32;
    let ow = (area.w.ceil().max(0.0) as u32).max(8);
    let oh = (area.h.ceil().max(0.0) as u32).max(8);
    (ox, oy, ow, oh)
}

/// Returns `true` when `inner` (with a 2px AA safety pad) lies strictly inside the current
/// slot surface bounds `(ox, oy, ow, oh)` so an `icon_override` update requires zero SwapChain
/// resize.
#[inline]
pub(crate) fn slot_area_covers_rect(
    origin: (i32, i32),
    size: (u32, u32),
    inner: GenieRect,
) -> bool {
    let pad = 2.0;
    let min_x = f64::from(origin.0);
    let min_y = f64::from(origin.1);
    let max_x = min_x + f64::from(size.0);
    let max_y = min_y + f64::from(size.1);
    inner.x - pad >= min_x
        && inner.y - pad >= min_y
        && inner.right() + pad <= max_x
        && inner.bottom() + pad <= max_y
}

/// Selects the fastest (shortest) valid monitor refresh period in seconds across multiple
/// concurrently animating windows (e.g. a 60 Hz secondary + 144 Hz primary display picks 144 Hz).
pub fn select_fastest_refresh_period_s(periods: impl IntoIterator<Item = f64>) -> Option<f64> {
    periods
        .into_iter()
        .filter(|p| p.is_finite() && *p > 0.0)
        .map(|p| p.clamp(MIN_REFRESH_PERIOD_S, MAX_REFRESH_PERIOD_S))
        .reduce(f64::min)
}
