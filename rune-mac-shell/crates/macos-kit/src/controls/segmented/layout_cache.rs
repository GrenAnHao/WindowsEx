//! Segmented control layout cache, label measurement, and separator fade tracker.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::Live;

use crate::interaction::Spring1D;

use super::MacSegmentedControl;

/// Separator fade duration in seconds when an adjacent segment becomes selected, hovered, or
/// scrubbed (`interactions.md` §1.4: `120ms`).
pub const SEGMENTED_SEPARATOR_FADE_SECS: f32 = 0.12;

/// Behavioral mode of [`MacSegmentedControl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SegmentedMode {
    /// Maintains a persistent selected index with a gliding active capsule indicator.
    #[default]
    Selectable,
    /// Momentary action segments with no persistent selection pill.
    Action,
}

/// Visual appearance style of the selected segment capsule in [`MacSegmentedControl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SegmentedStyle {
    /// macOS 27 standard elevated white (Light) / translucent glass (Dark) inset capsule with
    /// soft elevation shadow — used across toolbars, inspectors, settings, and general forms.
    #[default]
    Elevated,
    /// macOS 27 `207:14492` full-height flush system-accent (`Accents/Blue`) selected capsule
    /// with crisp white text (used for explicit accent selection & `Light/Dark Examples` parity).
    Accent,
}

/// Cached real laid-out geometry for a single segment inside [`MacSegmentedControl`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SegmentBox {
    pub x: f32,
    pub width: f32,
}

impl SegmentBox {
    #[inline]
    pub const fn new(x: f32, width: f32) -> Self {
        Self { x, width }
    }

    #[inline]
    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn contains_x(self, local_x: f32) -> bool {
        local_x >= self.x && local_x <= self.right()
    }
}

/// Estimates single-line horizontal text advance for a segment label (handles both CJK wide glyphs
/// and Latin/digit proportions accurately prior to Frame 1 layout callback).
pub fn estimate_segment_label_width_dip(label: &str, font_pt: f32) -> f32 {
    let scale = font_pt / 13.0;
    label
        .chars()
        .map(|c| {
            let cp = u32::from(c);
            let adv = if (0x2E80..=0x9FFF).contains(&cp)
                || (0xF900..=0xFAFF).contains(&cp)
                || (0xFF00..=0xFFEF).contains(&cp)
            {
                13.2
            } else if c.is_ascii_uppercase() {
                8.2
            } else if c == ' ' {
                3.8
            } else if matches!(c, 'i' | 'l' | 'I' | '|' | '.' | ',' | ':' | '·') {
                4.2
            } else {
                7.2
            };
            adv * scale
        })
        .sum()
}

/// Dynamic text-measured & layout-synced segment box cache shared across hit-testing, hover state,
/// adjacent separator auto-fade, and the gliding indicator springs (`indicator_x`, `indicator_w`).
///
/// Guarantees zero `total_width / N` drift when segments have variable label widths.
#[derive(Clone, Debug)]
pub struct SegmentedLayoutCache {
    track_x: f32,
    track_w: f32,
    boxes: Vec<SegmentBox>,
    indicator_x: Spring1D,
    indicator_w: Spring1D,
    has_measured_layout: bool,
    snap_next_indicator: bool,
}

impl Default for SegmentedLayoutCache {
    fn default() -> Self {
        Self {
            track_x: 0.0,
            track_w: 0.0,
            boxes: Vec::new(),
            indicator_x: Spring1D::snappy(0.0),
            indicator_w: Spring1D::snappy(0.0),
            has_measured_layout: false,
            snap_next_indicator: true,
        }
    }
}

impl SegmentedLayoutCache {
    /// Seeds initial proportional segment boxes directly from text-measured label widths so
    /// Frame 0 already renders tightly aligned before `El::on_layout_any` reports exact GPU rects.
    pub fn from_measured_widths(widths: &[f32]) -> Self {
        let mut boxes = Vec::with_capacity(widths.len());
        let mut cursor = 0.0_f32;
        for &w in widths {
            let cw = w.max(12.0);
            boxes.push(SegmentBox::new(cursor, cw));
            cursor += cw;
        }
        let (ix, iw) = boxes.first().map_or((0.0, 0.0), |b| (b.x, b.width));
        Self {
            track_x: 0.0,
            track_w: cursor,
            boxes,
            indicator_x: Spring1D::snappy(ix),
            indicator_w: Spring1D::snappy(iw),
            has_measured_layout: false,
            snap_next_indicator: true,
        }
    }

    #[inline]
    pub fn boxes(&self) -> &[SegmentBox] {
        &self.boxes
    }

    #[inline]
    pub fn segment_box(&self, index: usize) -> Option<SegmentBox> {
        self.boxes.get(index).copied()
    }

    /// Updates track origin `x` and measured total width from `El::on_layout_any`.
    pub fn record_track_origin(&mut self, abs_x: f32) {
        if abs_x.is_finite() {
            self.track_x = abs_x;
        }
    }

    /// Updates track origin `x` and width `w` from `El::on_layout_any`.
    pub fn record_track_rect(&mut self, abs_x: f32, width: f32) {
        if abs_x.is_finite() {
            self.track_x = abs_x;
        }
        if width.is_finite() && width > 1.0 {
            if self.has_measured_layout && (self.track_w - width).abs() > 0.5 {
                self.snap_next_indicator = true;
            }
            self.track_w = width;
        }
    }

    /// Resolves current `(x, w)` pairs for all `n` segments.
    pub fn resolved_rects(&self, n: usize, use_proportional: bool, width_hint: f32) -> Vec<(f32, f32)> {
        if use_proportional && self.has_measured_layout && !self.boxes.is_empty() {
            return self.boxes.iter().map(|b| (b.x, b.width)).collect();
        }
        let tw = if self.track_w > 1.0 {
            self.track_w
        } else {
            width_hint.max(n.max(1) as f32 * 24.0)
        };
        if !use_proportional {
            let sw = tw / n.max(1) as f32;
            return (0..n.max(1)).map(|i| (i as f32 * sw, sw)).collect();
        }
        self.boxes.iter().map(|b| (b.x, b.width)).collect()
    }

    /// Updates segment `index`'s exact laid-out box `[x, width]` relative to track origin.
    pub fn record_segment_layout(&mut self, index: usize, abs_x: f32, width: f32) -> bool {
        if !abs_x.is_finite() || !width.is_finite() || width <= 0.0 || index >= self.boxes.len() {
            return false;
        }
        let local_x = (abs_x - self.track_x).max(0.0);
        let next = SegmentBox::new(local_x, width);
        let prev = self.boxes[index];
        let was_measured = self.has_measured_layout;
        self.boxes[index] = next;
        self.has_measured_layout = true;
        if !was_measured {
            self.snap_next_indicator = true;
        }
        (prev.x - next.x).abs() > 0.25 || (prev.width - next.width).abs() > 0.25
    }

    /// Exact hit-test against cached segment geometry (NEVER divides `total_width / N`).
    pub fn hit_test(&self, local_x: f32) -> Option<usize> {
        self.boxes.iter().position(|b| b.contains_x(local_x))
    }

    /// Retargets `(indicator_x, indicator_w)` springs to segment `selected`'s exact cached box.
    pub fn sync_indicator(&mut self, selected: Option<usize>, reduce_motion: bool) {
        if let Some(b) = selected.and_then(|idx| self.segment_box(idx)) {
            self.indicator_x.set_target_with_motion(b.x, reduce_motion);
            self.indicator_w
                .set_target_with_motion(b.width, reduce_motion);
        }
    }

    pub fn step(&mut self, dt: f32, reduce_motion: bool) {
        self.indicator_x.step_with_motion(dt, reduce_motion);
        self.indicator_w.step_with_motion(dt, reduce_motion);
    }

    #[inline]
    pub const fn indicator_rect(&self) -> (f32, f32) {
        (self.indicator_x.value(), self.indicator_w.value())
    }

    #[inline]
    pub const fn has_measured_layout(&self) -> bool {
        self.has_measured_layout
    }
}

const MAX_CACHED_SEG_TRACKERS: usize = 256;

pub(super) struct SegmentedSeparatorTracker {
    hovered: Mutex<Option<usize>>,
    layout_cache: Mutex<SegmentedLayoutCache>,
    pub(super) seps: Vec<Live<f32>>,
    pub(super) scrub_lens_rect: Live<[f32; 4]>,
    pub(super) scrub_lens_opacity: Live<f32>,
    pub(super) scrub_active: AtomicBool,
    pub(super) last_drag: Mutex<Option<(Instant, f32)>>,
}

impl SegmentedSeparatorTracker {
    fn new(
        sep_count: usize,
        initial_widths: &[f32],
        selected: Option<usize>,
        hovered: Option<usize>,
        scrubbing: Option<usize>,
    ) -> Self {
        let mut seps = Vec::with_capacity(sep_count);
        for i in 0..sep_count {
            let show = MacSegmentedControl::is_separator_visible_with_hover(selected, hovered, scrubbing, i);
            seps.push(Live::new(if show { 1.0 } else { 0.0 }));
        }
        let mut cache = SegmentedLayoutCache::from_measured_widths(initial_widths);
        cache.sync_indicator(selected, true);
        Self {
            hovered: Mutex::new(hovered),
            layout_cache: Mutex::new(cache),
            seps,
            scrub_lens_rect: Live::new([0.0, -3.0, 48.0, 30.0]),
            scrub_lens_opacity: Live::new(0.0),
            scrub_active: AtomicBool::new(false),
            last_drag: Mutex::new(None),
        }
    }

    pub(super) fn record_track_rect(&self, abs_x: f32, width: f32) {
        if let Ok(mut g) = self.layout_cache.lock() {
            g.record_track_rect(abs_x, width);
        }
    }

    pub(super) fn resolved_rects(&self, n: usize, use_proportional: bool, width_hint: f32) -> Vec<(f32, f32)> {
        self.layout_cache
            .lock()
            .map_or_else(|_| Vec::new(), |g| g.resolved_rects(n, use_proportional, width_hint))
    }

    pub(super) fn sync_scrub_rest(&self, sel_rect: [f32; 4], reduce_motion: bool) {
        if self.scrub_active.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if reduce_motion {
            self.scrub_lens_rect.snap(sel_rect);
            self.scrub_lens_opacity.snap(0.0);
        } else {
            self.scrub_lens_rect.set(sel_rect);
            self.scrub_lens_opacity.set(0.0);
        }
    }

    pub(super) fn record_segment(&self, idx: usize, abs_x: f32, width: f32) -> bool {
        if let Ok(mut g) = self.layout_cache.lock() {
            g.record_segment_layout(idx, abs_x, width)
        } else {
            false
        }
    }

    pub(super) fn cached_box(&self, idx: usize) -> Option<SegmentBox> {
        self.layout_cache
            .lock()
            .ok()
            .and_then(|g| g.has_measured_layout().then(|| g.segment_box(idx)).flatten())
    }

    /// Consumes the one-shot initial/resize layout snap flag so Frame 0 -> Frame 1 layout
    /// measurement snaps the indicator instantaneously (`Spring::NONE`) instead of flying across
    /// neighboring segments, while subsequent user selection changes animate on `m.glide`.
    pub(super) fn take_indicator_snap(&self) -> bool {
        let Ok(mut g) = self.layout_cache.lock() else {
            return false;
        };
        if !g.has_measured_layout {
            return true;
        }
        if g.snap_next_indicator {
            g.snap_next_indicator = false;
            true
        } else {
            false
        }
    }

    pub(super) fn sync(
        &self,
        selected: Option<usize>,
        forced_hovered: Option<usize>,
        scrubbing: Option<usize>,
        reduce_motion: bool,
    ) {
        let live_hov = forced_hovered.or_else(|| {
            self.hovered
                .lock()
                .ok()
                .and_then(|g| *g)
        });
        for (i, live) in self.seps.iter().enumerate() {
            let show = MacSegmentedControl::is_separator_visible_with_hover(
                selected,
                live_hov,
                scrubbing,
                i,
            );
            let target = if show { 1.0 } else { 0.0 };
            if reduce_motion {
                live.snap(target);
            } else {
                live.set(target);
            }
        }
    }

    pub(super) fn set_hover(
        &self,
        index: usize,
        entered: bool,
        selected: Option<usize>,
        scrubbing: Option<usize>,
        reduce_motion: bool,
    ) {
        let next_hov = if let Ok(mut guard) = self.hovered.lock() {
            if entered {
                *guard = Some(index);
            } else if *guard == Some(index) {
                *guard = None;
            }
            *guard
        } else {
            None
        };
        for (i, live) in self.seps.iter().enumerate() {
            let show = MacSegmentedControl::is_separator_visible_with_hover(
                selected,
                next_hov,
                scrubbing,
                i,
            );
            let target = if show { 1.0 } else { 0.0 };
            if reduce_motion {
                live.snap(target);
            } else {
                live.set(target);
            }
        }
    }
}

type SegTrackerCache = Vec<((u64, String, usize), Arc<SegmentedSeparatorTracker>)>;

thread_local! {
    static SEG_TRACKERS: RefCell<SegTrackerCache> = const { RefCell::new(Vec::new()) };
}

pub(super) fn cached_seg_tracker(
    key: Option<&str>,
    sep_count: usize,
    initial_widths: &[f32],
    selected: Option<usize>,
    hovered: Option<usize>,
    scrubbing: Option<usize>,
) -> Arc<SegmentedSeparatorTracker> {
    let Some(k) = key else {
        return Arc::new(SegmentedSeparatorTracker::new(
            sep_count,
            initial_widths,
            selected,
            hovered,
            scrubbing,
        ));
    };
    let cache_key = (rune::current_runtime_id(), k.to_owned(), sep_count);
    SEG_TRACKERS.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some((_, existing)) = entries.iter().find(|(ek, _)| *ek == cache_key) {
            return Arc::clone(existing);
        }
        if entries.len() >= MAX_CACHED_SEG_TRACKERS {
            entries.retain(|(_, t)| Arc::strong_count(t) > 1);
            if entries.len() >= MAX_CACHED_SEG_TRACKERS {
                entries.clear();
            }
        }
        let tracker = Arc::new(SegmentedSeparatorTracker::new(
            sep_count,
            initial_widths,
            selected,
            hovered,
            scrubbing,
        ));
        entries.push((cache_key, Arc::clone(&tracker)));
        tracker
    })
}
