use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, OnceLock};

use super::liquid_glass::LiquidGlassSpec;
use super::primitives::{AnalyticDotSpec, ConicWheelSpec, SquircleIconSpec};
use super::progressive_blur::ProgressiveBlurSpec;

const SPEC_POOL_CAPACITY: usize = 4096;

struct PoolEntry<T> {
    spec: T,
    handle: u32,
    last_touch: u64,
}

struct SpecPool<T> {
    entries: Vec<PoolEntry<T>>,
    by_spec: HashMap<T, usize>,
    cursor: usize,
    next_gen: u32,
    tick: u64,
}

impl<T: Clone + Eq + Hash> SpecPool<T> {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            by_spec: HashMap::new(),
            cursor: 0,
            next_gen: 1,
            tick: 0,
        }
    }

    fn make_handle(epoch: u32, slot: usize) -> u32 {
        // Keep top 2 bits clear so `f32::from_bits(handle)` is never NaN/Inf.
        let g = (epoch & 0x0003_FFFF).max(1);
        (g << 12) | (slot as u32 & 0x0FFF)
    }

    fn intern(&mut self, spec: T) -> u32 {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(&idx) = self.by_spec.get(&spec) {
            self.entries[idx].last_touch = tick;
            return self.entries[idx].handle;
        }
        let epoch = self.next_gen;
        self.next_gen = (self.next_gen + 1) & 0x0003_FFFF;
        if self.next_gen == 0 {
            self.next_gen = 1;
        }
        if self.entries.len() < SPEC_POOL_CAPACITY {
            let idx = self.entries.len();
            let handle = Self::make_handle(epoch, idx);
            let spec_clone = spec.clone();
            self.entries.push(PoolEntry {
                spec,
                handle,
                last_touch: tick,
            });
            self.by_spec.insert(spec_clone, idx);
            return handle;
        }
        let mut victim = self.cursor;
        let mut oldest_touch = u64::MAX;
        for _ in 0..SPEC_POOL_CAPACITY {
            let idx = self.cursor;
            self.cursor = (self.cursor + 1) % SPEC_POOL_CAPACITY;
            let touch = self.entries[idx].last_touch;
            if tick.saturating_sub(touch) >= 1024 {
                victim = idx;
                break;
            }
            if touch < oldest_touch {
                oldest_touch = touch;
                victim = idx;
            }
        }
        let old = self.entries[victim].spec.clone();
        self.by_spec.remove(&old);
        let handle = Self::make_handle(epoch, victim);
        let spec_clone = spec.clone();
        self.entries[victim] = PoolEntry {
            spec,
            handle,
            last_touch: tick,
        };
        self.by_spec.insert(spec_clone, victim);
        handle
    }

    fn lookup(&self, handle: u32) -> Option<T> {
        if handle == 0 {
            return None;
        }
        let idx = (handle & 0x0FFF) as usize;
        self.entries
            .get(idx)
            .filter(|e| e.handle == handle)
            .map(|e| e.spec.clone())
    }
}

fn liquid_glass_pool() -> &'static Mutex<SpecPool<LiquidGlassSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<LiquidGlassSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn progressive_blur_pool() -> &'static Mutex<SpecPool<ProgressiveBlurSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<ProgressiveBlurSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn conic_wheel_pool() -> &'static Mutex<SpecPool<ConicWheelSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<ConicWheelSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn squircle_icon_pool() -> &'static Mutex<SpecPool<SquircleIconSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<SquircleIconSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

fn analytic_dot_pool() -> &'static Mutex<SpecPool<AnalyticDotSpec>> {
    static POOL: OnceLock<Mutex<SpecPool<AnalyticDotSpec>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(SpecPool::new()))
}

pub(super) fn intern_liquid_glass(spec: LiquidGlassSpec) -> u32 {
    liquid_glass_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_liquid_glass(handle: u32) -> Option<LiquidGlassSpec> {
    liquid_glass_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(super) fn intern_progressive_blur(spec: ProgressiveBlurSpec) -> u32 {
    progressive_blur_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_progressive_blur(handle: u32) -> Option<ProgressiveBlurSpec> {
    progressive_blur_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(super) fn intern_conic_wheel(spec: ConicWheelSpec) -> u32 {
    conic_wheel_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_conic_wheel(handle: u32) -> Option<ConicWheelSpec> {
    conic_wheel_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(super) fn intern_squircle_icon(spec: SquircleIconSpec) -> u32 {
    squircle_icon_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_squircle_icon(handle: u32) -> Option<SquircleIconSpec> {
    squircle_icon_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}

pub(super) fn intern_analytic_dot(spec: AnalyticDotSpec) -> u32 {
    analytic_dot_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .intern(spec)
}

pub(crate) fn lookup_analytic_dot(handle: u32) -> Option<AnalyticDotSpec> {
    analytic_dot_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .lookup(handle)
}
