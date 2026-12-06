//! macOS 27.0.2 `MacSegmentedControl` (`Selectable` & `Action` modes).
//!
//! Features:
//! - Full-height flush system-accent selection capsule across BOTH `ContentArea` (`Accents/Blue`)
//!   and `OverGlass` (`Accents - Vibrant/Blue` + crisp white text, zero inset, zero drop shadow;
//!   `T3-P0-05`).
//! - Translucent Light track (`#000@0.02 + #000@0.08`, removing opaque `#E5E5EA`; `T3-P0-06`).
//! - Inactive window selected segment renders a full-height shadowless `0.10` fill (`T3-P1-07`).
//! - Selected segment label weight `500.0`, unselected labels directly use `palette.label_primary`
//!   (no secondary alpha multiply; `T3-P2-01`), and `1.0pt @ 0.25` `_Separator` dividers auto-fade
//!   in `120ms` when adjacent to selected, hovered, or scrubbed segments (`interactions.md` §1.4).
//! - Shared roaming indicator + Press & Scrub `MagnifyLens` state machine
//!   ([`MacSegmentedScrubState`]) with asymptotic rubber-band overscroll (`interactions.md` §1.4).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{
    Anim, Color, Curve, Direction, Drag, Easing, El, Icon, Live, Orientation, Phase, Shadow,
    Spring, TextStyle, Tx, el, icon, row, text,
};

use crate::interaction::{
    PointerEndOutcome, PointerPhase, PointerSession, RUBBER_BAND_CONTROL_COEFF,
    RUBBER_BAND_CONTROL_LIMIT, Spring1D, TransientGlassDriver, rubber_band_signed,
};
use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::MacMotion;
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{
    ControlBgRole, FigmaBlendMode, MacAccent, blend_srgb_over, over_color, srgb_rgba,
};
use crate::tokens::sizes::{
    BUTTON_RADIUS, ControlSize, GLOBAL_FONT_SIZE, GLOBAL_HEIGHT, SEGMENTED_MARGINS,
    SEGMENTED_SEPARATOR_HEIGHT,
};

use super::{
    ControlActs, effective_state, hover_overlay_color, press_overlay_color, resolved_theme,
    slice_at,
};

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
        self.boxes[index] = next;
        self.has_measured_layout = true;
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

struct SegmentedSeparatorTracker {
    hovered: Mutex<Option<usize>>,
    layout_cache: Mutex<SegmentedLayoutCache>,
    seps: Vec<Live<f32>>,
    scrub_lens_rect: Live<[f32; 4]>,
    scrub_lens_opacity: Live<f32>,
    scrub_active: AtomicBool,
    last_drag: Mutex<Option<(Instant, f32)>>,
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

    fn record_track_rect(&self, abs_x: f32, width: f32) {
        if let Ok(mut g) = self.layout_cache.lock() {
            g.record_track_rect(abs_x, width);
        }
    }

    fn resolved_rects(&self, n: usize, use_proportional: bool, width_hint: f32) -> Vec<(f32, f32)> {
        self.layout_cache
            .lock()
            .map_or_else(|_| Vec::new(), |g| g.resolved_rects(n, use_proportional, width_hint))
    }

    fn sync_scrub_rest(&self, sel_rect: [f32; 4], reduce_motion: bool) {
        if self.scrub_active.load(Ordering::Relaxed) {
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

    fn record_segment(&self, idx: usize, abs_x: f32, width: f32) -> bool {
        if let Ok(mut g) = self.layout_cache.lock() {
            g.record_segment_layout(idx, abs_x, width)
        } else {
            false
        }
    }

    fn cached_box(&self, idx: usize) -> Option<SegmentBox> {
        self.layout_cache
            .lock()
            .ok()
            .and_then(|g| g.has_measured_layout().then(|| g.segment_box(idx)).flatten())
    }

    fn sync(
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

    fn set_hover(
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

fn cached_seg_tracker(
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

/// Shared roaming indicator & Press-and-Scrub `MagnifyLens` controller (`interactions.md` §1.4).
///
/// - Clicking another segment smoothly glides the shared `(indicator_x, indicator_w)` springs to
///   the new segment width without resetting velocity.
/// - Pressing and holding on the currently selected segment liquefies it (`active_spring -> 1.0`)
///   into a transparent `MagnifyLens` droplet that scrubs continuously across segments with
///   asymptotic rubber-band damping at both track ends, snapping on release to the segment with
///   greatest horizontal overlap.
#[derive(Clone, Debug)]
pub struct MacSegmentedScrubState {
    pointer: PointerSession,
    indicator_x: Spring1D,
    indicator_w: Spring1D,
    glass: TransientGlassDriver,
    scrubbing: bool,
    grab_offset_x: f32,
    active_segment: Option<usize>,
    hovered_segment: Option<usize>,
}

impl Default for MacSegmentedScrubState {
    fn default() -> Self {
        Self::new(0.0, 0.0)
    }
}

impl MacSegmentedScrubState {
    /// Creates a settled roaming indicator controller initialized at `(x, width)`.
    #[inline]
    pub fn new(initial_x: f32, initial_w: f32) -> Self {
        Self {
            pointer: PointerSession::new(),
            indicator_x: Spring1D::snappy(initial_x),
            indicator_w: Spring1D::snappy(initial_w.max(0.0)),
            glass: TransientGlassDriver::segmented_lens(),
            scrubbing: false,
            grab_offset_x: 0.0,
            active_segment: None,
            hovered_segment: None,
        }
    }

    /// Current horizontal `(x, width)` of the shared roaming indicator in track-local DIPs.
    #[inline]
    pub const fn indicator_rect(&self) -> (f32, f32) {
        (self.indicator_x.value(), self.indicator_w.value())
    }

    /// Current `MagnifyLens` liquefaction presence in `[0.0, 1.0]`.
    #[inline]
    pub fn lens_presence(&self) -> f32 {
        self.glass.presence()
    }

    /// Returns `true` while Press-and-Scrub lensing is actively engaged.
    #[inline]
    pub const fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    /// Currently hovered or scrubbed-over segment index (used to hide adjacent separators).
    #[inline]
    pub const fn hovered_segment(&self) -> Option<usize> {
        self.hovered_segment
    }

    /// Current live target segment under the roaming capsule while scrubbing.
    #[inline]
    pub const fn active_segment(&self) -> Option<usize> {
        self.active_segment
    }

    /// Current pointer capture phase.
    #[inline]
    pub const fn pointer_phase(&self) -> PointerPhase {
        self.pointer.phase()
    }

    /// Returns `true` when any position, width, or lens spring still requires frame ticks.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.indicator_x.is_animating()
            || self.indicator_w.is_animating()
            || self.glass.is_animating()
    }

    /// Updates hover state when pointer moves over the control without pressing.
    #[inline]
    pub fn set_hovered_segment(&mut self, index: Option<usize>) {
        self.hovered_segment = index;
    }

    /// Glides the shared indicator cleanly to `seg_rect = (x, width)` while inheriting velocity.
    pub fn glide_to(&mut self, seg_rect: (f32, f32), index: usize, reduce_motion: bool) {
        self.active_segment = Some(index);
        self.indicator_x
            .set_target_with_motion(seg_rect.0, reduce_motion);
        self.indicator_w
            .set_target_with_motion(seg_rect.1.max(0.0), reduce_motion);
    }

    /// Starts pointer capture on `MouseDown(Left)`. When `on_selected_segment == true`, activates
    /// Press-and-Scrub `MagnifyLens` liquefaction immediately (`active_spring -> 1.0`).
    pub fn begin_press(
        &mut self,
        pos: [f32; 2],
        selected: Option<usize>,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) {
        self.pointer.begin(pos);
        let hit_idx = Self::segment_at_x(pos[0], seg_rects);
        self.hovered_segment = hit_idx;
        let on_selected = selected.is_some() && hit_idx == selected;
        if let Some(sel) = selected
            && sel < seg_rects.len()
        {
            let (sx, sw) = seg_rects[sel];
            if self.indicator_w.value() <= 0.0 {
                self.indicator_x.snap(sx);
                self.indicator_w.snap(sw);
            }
            if on_selected {
                self.scrubbing = true;
                self.active_segment = Some(sel);
                self.grab_offset_x = pos[0] - (sx + sw * 0.5);
                self.glass.set_active(true, reduce_motion);
                let u = if sw > 1e-3 {
                    ((pos[0] - sx) / sw).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                self.glass.set_pointer_uv([u, 0.5]);
            }
        }
    }

    /// Updates pointer motion: tracks Press-and-Scrub roaming lens with asymptotic rubber-band
    /// overscroll at both track edges, or updates hovered segment.
    pub fn update_pointer(
        &mut self,
        pos: [f32; 2],
        inside_track: bool,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.pointer.update(pos, inside_track);
        if seg_rects.is_empty() {
            return phase;
        }
        if self.scrubbing {
            let first = seg_rects[0];
            let last = seg_rects[seg_rects.len() - 1];
            let track_min = first.0;
            let track_max = last.0 + last.1;
            let track_span = (track_max - track_min).max(1.0);
            let pill_w = self.indicator_w.target().max(first.1);
            let min_x = track_min;
            let max_x = (track_max - pill_w).max(min_x);
            let raw_x = pos[0] - self.grab_offset_x - pill_w * 0.5;
            let limit_px = track_span * RUBBER_BAND_CONTROL_LIMIT;
            let damped_x =
                rubber_band_signed(raw_x, min_x, max_x, limit_px, RUBBER_BAND_CONTROL_COEFF);
            self.indicator_x
                .set_target_with_motion(damped_x, reduce_motion);

            let best = Self::segment_with_max_overlap(damped_x, pill_w, seg_rects);
            self.active_segment = best;
            self.hovered_segment = best;
            if let Some(idx) = best {
                self.indicator_w
                    .set_target_with_motion(seg_rects[idx].1, reduce_motion);
            }
            let vx = self.pointer.velocity_px_per_sec()[0];
            self.glass.set_drag_velocity(vx, reduce_motion);
            let u = ((pos[0] - track_min) / track_span).clamp(0.0, 1.0);
            self.glass.set_pointer_uv([u, 0.5]);
        } else {
            self.hovered_segment = if inside_track {
                Self::segment_at_x(pos[0], seg_rects)
            } else {
                None
            };
        }
        phase
    }

    /// Finishes pointer capture on `MouseUp`, returning the committed segment index (if any) and
    /// snapping the roaming indicator cleanly onto the winning segment while collapsing the lens.
    pub fn end_press(
        &mut self,
        pos: [f32; 2],
        inside_track: bool,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) -> (PointerEndOutcome, Option<usize>) {
        let was_scrubbing = self.scrubbing;
        let outcome = self.pointer.end(pos, inside_track);
        self.scrubbing = false;
        self.glass.set_active(false, reduce_motion);

        if seg_rects.is_empty() {
            return (outcome, None);
        }

        let chosen = if was_scrubbing {
            let (ix, iw) = self.indicator_rect();
            Self::segment_with_max_overlap(ix, iw, seg_rects)
                .or_else(|| Self::segment_at_x(pos[0], seg_rects))
        } else if matches!(outcome, PointerEndOutcome::Clicked) {
            Self::segment_at_x(pos[0], seg_rects)
        } else {
            None
        };

        if let Some(idx) = chosen {
            let vel_x = self.pointer.velocity_px_per_sec()[0] * 0.15;
            if !reduce_motion {
                self.indicator_x.set_velocity(vel_x);
            }
            self.glide_to(seg_rects[idx], idx, reduce_motion);
        }
        (outcome, chosen)
    }

    /// Cancels an active capture session (e.g. `Escape` or `WindowLostFocus`).
    pub fn cancel(&mut self, reduce_motion: bool) -> PointerEndOutcome {
        self.scrubbing = false;
        self.glass.set_active(false, reduce_motion);
        self.pointer.cancel()
    }

    /// Advances indicator position, width, and `MagnifyLens` springs by `dt` seconds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) {
        self.indicator_x.step_with_motion(dt, reduce_motion);
        self.indicator_w.step_with_motion(dt, reduce_motion);
        self.glass.step(dt, reduce_motion);
    }

    /// Finds the segment index containing `x` (clamping to edges when inside track bounds).
    pub fn segment_at_x(x: f32, seg_rects: &[(f32, f32)]) -> Option<usize> {
        for (i, &(sx, sw)) in seg_rects.iter().enumerate() {
            if x >= sx && x <= sx + sw {
                return Some(i);
            }
        }
        None
    }

    /// Finds the segment index with the largest horizontal overlap against `[pill_x, pill_x + pill_w]`.
    pub fn segment_with_max_overlap(
        pill_x: f32,
        pill_w: f32,
        seg_rects: &[(f32, f32)],
    ) -> Option<usize> {
        let p0 = pill_x;
        let p1 = pill_x + pill_w.max(0.0);
        let mut best_idx = None;
        let mut best_overlap = -1.0_f32;
        for (i, &(sx, sw)) in seg_rects.iter().enumerate() {
            let overlap = (p1.min(sx + sw) - p0.max(sx)).max(0.0);
            if overlap > best_overlap {
                best_overlap = overlap;
                best_idx = Some(i);
            }
        }
        if best_overlap > 0.0 {
            best_idx
        } else if seg_rects.is_empty() {
            None
        } else {
            let center = p0 + pill_w * 0.5;
            if center < seg_rects[0].0 {
                Some(0)
            } else {
                Some(seg_rects.len() - 1)
            }
        }
    }
}

/// Segment metadata entry for [`MacSegmentedControl`].
#[derive(Clone, Debug, Default)]
pub struct MacSegment {
    pub label: String,
    pub icon: Option<&'static Icon>,
    pub disabled: bool,
    pub help: Option<String>,
    pub state: Option<ControlState>,
}

impl MacSegment {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            disabled: false,
            help: None,
            state: None,
        }
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = Some(state);
        self
    }
}

#[derive(Clone, Copy)]
struct SegScrubEnv {
    seg_count: usize,
    use_proportional: bool,
    sel_idx: usize,
    track_h: f32,
    reduce_motion: bool,
    velocity_stretch: f32,
    lens_expand_scale: f32,
    rubber_limit: f32,
    rubber_coeff: f32,
    total_width_hint: f32,
}

fn step_segmented_scrub_live(
    tracker: &SegmentedSeparatorTracker,
    env: SegScrubEnv,
    d: &mut Drag,
    tx: &mut Tx,
) -> Option<usize> {
    let rects = tracker.resolved_rects(env.seg_count, env.use_proportional, env.total_width_hint);
    let (sel_x, sel_w) = rects
        .get(env.sel_idx)
        .copied()
        .unwrap_or((0.0, 48.0));
    let rtl = d.direction() == Direction::Rtl;
    let local_seg_x = if rtl { d.w - d.x } else { d.x };
    let local_seg_start = if rtl { d.w - d.start_x } else { d.start_x };
    let track_x = sel_x + local_seg_x;
    let grab_off = (sel_x + local_seg_start) - (sel_x + sel_w * 0.5);

    let exp_mul = (env.lens_expand_scale / 1.55).clamp(0.82, 1.32);
    let pad_w = 8.0 * exp_mul;
    let base_lw = sel_w + pad_w;
    let base_lh = env.track_h + 6.0 * exp_mul;

    let first = rects.first().copied().unwrap_or((sel_x, sel_w));
    let last = rects.last().copied().unwrap_or((sel_x, sel_w));
    let track_min = first.0;
    let track_max = last.0 + last.1;
    let track_span = (track_max - track_min).max(1.0);
    let min_cx = track_min + sel_w * 0.5;
    let max_cx = (track_max - sel_w * 0.5).max(min_cx);

    match d.phase {
        Phase::Down => {
            tracker.scrub_active.store(true, Ordering::Relaxed);
            if let Ok(mut slot) = tracker.last_drag.lock() {
                *slot = Some((Instant::now(), track_x));
            }
            let cx = sel_x + sel_w * 0.5;
            let rect = [cx - base_lw * 0.5, (env.track_h - base_lh) * 0.5, base_lw, base_lh];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rect);
                tracker.scrub_lens_opacity.snap(1.0);
            } else {
                tracker.scrub_lens_rect.set(rect);
                tracker.scrub_lens_opacity.set(1.0);
            }
            tx.live_only();
            None
        }
        Phase::Move => {
            let now = Instant::now();
            let vx = if let Ok(mut slot) = tracker.last_drag.lock() {
                let vel = if let Some((prev_t, prev_x)) = *slot {
                    let dt = now.saturating_duration_since(prev_t).as_secs_f32().max(0.004);
                    ((track_x - prev_x) / dt).clamp(-2400.0, 2400.0)
                } else {
                    0.0
                };
                *slot = Some((now, track_x));
                vel
            } else {
                0.0
            };

            let raw_cx = track_x - grab_off;
            let damped_cx = if env.reduce_motion {
                raw_cx.clamp(min_cx, max_cx)
            } else {
                rubber_band_signed(
                    raw_cx,
                    min_cx,
                    max_cx,
                    track_span * env.rubber_limit,
                    env.rubber_coeff,
                )
            };
            let (sx, sy) = if env.reduce_motion {
                (1.0, 1.0)
            } else {
                let overscroll = (raw_cx - raw_cx.clamp(min_cx, max_cx)).abs() / track_span;
                let vel_gain = (env.velocity_stretch / 0.14).clamp(0.0, 3.0);
                let stretch = (vx.abs() * 0.00010 * vel_gain + overscroll * 0.36).clamp(0.0, 0.22);
                let sx = 1.0 + stretch;
                (sx, 1.0 / sx.sqrt())
            };

            let best = MacSegmentedScrubState::segment_with_max_overlap(
                damped_cx - sel_w * 0.5,
                sel_w,
                &rects,
            );
            let target_w = best
                .and_then(|idx| rects.get(idx).map(|r| r.1))
                .unwrap_or(sel_w);
            let lw = (target_w + pad_w) * sx;
            let lh = base_lh * sy;
            let rect = [damped_cx - lw * 0.5, (env.track_h - lh) * 0.5, lw, lh];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rect);
            } else {
                tracker.scrub_lens_rect.set(rect);
            }
            if let Some(b_idx) = best {
                tracker.set_hover(b_idx, true, Some(env.sel_idx), best, env.reduce_motion);
            }
            tx.live_only();
            None
        }
        Phase::Up => {
            tracker.scrub_active.store(false, Ordering::Relaxed);
            if let Ok(mut slot) = tracker.last_drag.lock() {
                *slot = None;
            }
            let moved = (d.x - d.start_x).hypot(d.y - d.start_y);
            let chosen = if d.cancelled() || moved < 3.0 {
                None
            } else {
                let raw_cx = track_x - grab_off;
                let clamped_cx = raw_cx.clamp(min_cx, max_cx);
                MacSegmentedScrubState::segment_with_max_overlap(
                    clamped_cx - sel_w * 0.5,
                    sel_w,
                    &rects,
                )
            };
            let rest_idx = chosen.unwrap_or(env.sel_idx);
            let (rx, rw) = rects.get(rest_idx).copied().unwrap_or((sel_x, sel_w));
            let rest_w = rw + pad_w * 0.5;
            let rest_h = env.track_h;
            let rest_rect = [
                rx + (rw - rest_w) * 0.5,
                (env.track_h - rest_h) * 0.5,
                rest_w,
                rest_h,
            ];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rest_rect);
                tracker.scrub_lens_opacity.snap(0.0);
            } else {
                tracker.scrub_lens_rect.set(rest_rect);
                tracker.scrub_lens_opacity.set(0.0);
            }
            if let Some(next_idx) = chosen.filter(|&idx| idx != env.sel_idx) {
                Some(next_idx)
            } else {
                tx.live_only();
                None
            }
        }
    }
}

type BindSegScrubFn = Rc<dyn Fn(El, Arc<SegmentedSeparatorTracker>, SegScrubEnv) -> El>;

/// Official macOS 27 segmented control with shared roaming pill, Press & Scrub `MagnifyLens`,
/// and `120ms` adjacent separator auto-fade.
pub struct MacSegmentedControl {
    segments: Vec<MacSegment>,
    selected: Option<usize>,
    hovered: Option<usize>,
    scrubbing: Option<usize>,
    scrub_lens_presence: f32,
    scrub_indicator_rect: Option<(f32, f32)>,
    mode: SegmentedMode,
    style: SegmentedStyle,
    as_tabs: bool,
    label: Option<String>,
    width: Option<f32>,
    fill_width: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    on_select: Option<Rc<dyn Fn(usize) -> ControlActs>>,
    on_scrub_bind: Option<BindSegScrubFn>,
}

impl MacSegmentedControl {
    pub fn new<S: AsRef<str>>(labels: &[S], selected: Option<usize>) -> Self {
        let segments = labels
            .iter()
            .map(|l| MacSegment::new(l.as_ref()))
            .collect();
        Self {
            segments,
            selected,
            hovered: None,
            scrubbing: None,
            scrub_lens_presence: 0.0,
            scrub_indicator_rect: None,
            mode: SegmentedMode::Selectable,
            style: SegmentedStyle::Elevated,
            as_tabs: false,
            label: None,
            width: None,
            fill_width: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            on_select: None,
            on_scrub_bind: None,
        }
    }

    pub fn from_segments(segments: Vec<MacSegment>, selected: Option<usize>) -> Self {
        Self {
            segments,
            selected,
            hovered: None,
            scrubbing: None,
            scrub_lens_presence: 0.0,
            scrub_indicator_rect: None,
            mode: SegmentedMode::Selectable,
            style: SegmentedStyle::Elevated,
            as_tabs: false,
            label: None,
            width: None,
            fill_width: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            on_select: None,
            on_scrub_bind: None,
        }
    }

    pub fn mode(mut self, mode: SegmentedMode) -> Self {
        self.mode = mode;
        self
    }

    /// Selects the visual style of the active segment pill (`Elevated` white/glass capsule by
    /// default, or `Accent` full-height system-accent fill matching `207:14492`).
    pub fn style(mut self, style: SegmentedStyle) -> Self {
        self.style = style;
        self
    }

    pub fn as_tabs(mut self, as_tabs: bool) -> Self {
        self.as_tabs = as_tabs;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(40.0));
        self
    }

    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
        self
    }

    pub fn icon(mut self, index: usize, icon: &'static Icon) -> Self {
        if index < self.segments.len() {
            self.segments[index].icon = Some(icon);
        }
        self
    }

    pub fn segment_disabled(mut self, index: usize, disabled: bool) -> Self {
        if index < self.segments.len() {
            self.segments[index].disabled = disabled;
        }
        self
    }

    pub fn segment_state(mut self, index: usize, state: ControlState) -> Self {
        if index < self.segments.len() {
            self.segments[index].state = Some(state);
        }
        self
    }

    /// Marks the currently hovered segment index so adjacent separators fade out in `120ms`.
    pub fn hovered_segment(mut self, index: Option<usize>) -> Self {
        self.hovered = index;
        self
    }

    /// Drives the transient Press-and-Scrub `MagnifyLens` presence in `[0.0, 1.0]`.
    pub fn scrub_lens_presence(mut self, presence: f32) -> Self {
        self.scrub_lens_presence = if presence.is_finite() {
            presence.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self
    }

    /// Binds a live [`MacSegmentedScrubState`] driving roaming indicator position/width, adjacent
    /// separator auto-fade, and Press-and-Scrub `MagnifyLens` refraction.
    pub fn scrub_state(mut self, scrub: &MacSegmentedScrubState) -> Self {
        self.hovered = scrub.hovered_segment();
        self.scrubbing = if scrub.is_scrubbing() {
            scrub.active_segment()
        } else {
            None
        };
        self.scrub_lens_presence = scrub.lens_presence();
        let (x, w) = scrub.indicator_rect();
        if w > 0.0 && (scrub.is_scrubbing() || scrub.is_animating()) {
            self.scrub_indicator_rect = Some((x, w));
        }
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_select<S: 'static>(self, f: impl Fn(&mut S, usize) + Clone + 'static) -> Self {
        self.on_select_tx(move |s: &mut S, idx, _| f(s, idx))
    }

    pub fn on_select_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    ) -> Self {
        let f_sel = Rc::new(f);
        let f_press = Rc::clone(&f_sel);
        let f_scrub = Rc::clone(&f_sel);
        self.on_select = Some(Rc::new(move |idx| {
            let f_cb = Rc::clone(&f_press);
            let mut acts = ControlActs::default();
            acts.press_tx(move |s: &mut S, tx: &mut Tx| f_cb(s, idx, tx));
            acts
        }));
        self.on_scrub_bind = Some(Rc::new(
            move |seg: El, tracker: Arc<SegmentedSeparatorTracker>, env: SegScrubEnv| {
                let f_cb = Rc::clone(&f_scrub);
                seg.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    if let Some(chosen) = step_segmented_scrub_live(&tracker, env, d, tx) {
                        f_cb(s, chosen, tx);
                    }
                })
            },
        ));
        self
    }

    /// Returns whether the `_Separator` between segment `left_index` and `left_index + 1` is visible.
    /// Separators adjacent to the active/selected segment are automatically hidden.
    #[inline]
    pub const fn is_separator_visible(selected: Option<usize>, left_index: usize) -> bool {
        Self::is_separator_visible_with_hover(selected, None, None, left_index)
    }

    /// Full `interactions.md` §1.4 separator visibility rule: hides the divider between `left_index`
    /// and `left_index + 1` whenever either neighbor is selected, hovered, or actively scrubbed over.
    #[inline]
    pub const fn is_separator_visible_with_hover(
        selected: Option<usize>,
        hovered: Option<usize>,
        scrubbing: Option<usize>,
        left_index: usize,
    ) -> bool {
        const fn touches(idx: Option<usize>, left: usize) -> bool {
            match idx {
                Some(i) => i == left || i == left + 1,
                None => false,
            }
        }
        !(touches(selected, left_index)
            || touches(hovered, left_index)
            || touches(scrubbing, left_index))
    }

    /// Resolves the exact translucent track fill (`T3-P0-06`):
    /// Light `#000@0.02 + #000@0.08` (`alpha = 0.0984`), Dark `#FFF@0.02 + #FFF@0.07`, or `>= 0.96`
    /// matte under `reduce_transparency`.
    pub fn resolved_track_fill(theme: &MacTheme) -> Color {
        if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(36, 38, 46, 0.96)
            } else {
                srgb_rgba(232, 234, 240, 0.98)
            }
        } else if theme.context == SurfaceContext::OverGlass {
            let bg = theme.control_bg(ControlBgRole::Bordered, ControlState::Rest, false, true);
            over_color(bg.fill, theme.palette().fill_quinary)
        } else if theme.dark {
            // `#FFF@0.02` (`Fills - Opaque/Quinary`) + `#FFF@0.07` (`_Control BG/Bordered`)
            over_color(Color::WHITE.alpha(0.07), Color::WHITE.alpha(0.02))
        } else {
            // `#000@0.02` (`Fills - Opaque/Quinary`) + `#000@0.08` (`_Control BG/Bordered`)
            over_color(Color::BLACK.alpha(0.08), Color::BLACK.alpha(0.02))
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let all_disabled = eff_state == ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;
        let h = GLOBAL_HEIGHT.for_size(sz);
        let margin_x = SEGMENTED_MARGINS.for_size(sz);
        let sep_h = SEGMENTED_SEPARATOR_HEIGHT.for_size(sz);
        let n = self.segments.len().max(1);
        let seg_phys = eff_theme
            .resolve_component_tuning(OpticalComponentKind::Segmented)
            .physics;
        let glide = MacMotion::resolve(
            Spring::new(
                seg_phys.settle_response_s.clamp(0.06, 0.80),
                (1.0 - seg_phys.settle_damping).clamp(0.0, 0.45),
            ),
            eff_theme.reduce_motion,
        );
        let lens_spring = MacMotion::resolve(
            Spring::new(
                seg_phys.press_response_s.clamp(0.05, 0.60),
                (1.0 - seg_phys.press_damping).clamp(0.0, 0.45),
            ),
            eff_theme.reduce_motion,
        );
        let jelly_spring = MacMotion::resolve(
            Spring::new(0.24, (1.0 - seg_phys.jelly_damping).clamp(0.0, 0.72)),
            eff_theme.reduce_motion,
        );
        let sep_fade_anim: Anim = if eff_theme.reduce_motion {
            Anim::INSTANT
        } else {
            Curve::tween(SEGMENTED_SEPARATOR_FADE_SECS, Easing::EASE_OUT).into()
        };
        let sep_fade_spring = MacMotion::resolve(
            Spring::new(SEGMENTED_SEPARATOR_FADE_SECS, 0.0),
            eff_theme.reduce_motion,
        );

        let corner_r = BUTTON_RADIUS.for_size(sz);
        let is_full_capsule = corner_r >= h * 0.48;
        let resolved_track_r = if is_full_capsule { h * 0.5 } else { corner_r };
        let track_fill = Self::resolved_track_fill(&eff_theme);

        let font_pt = GLOBAL_FONT_SIZE.for_size(sz);
        let ic_size = match sz {
            ControlSize::Mini => 10.0,
            ControlSize::Small => 12.0,
            ControlSize::Medium => 13.0,
            ControlSize::Large | ControlSize::ExtraLarge => 14.0,
        };
        let cell_px = if self.width.is_some() || self.fill_width {
            (margin_x * 0.55).clamp(4.0, 7.0)
        } else {
            margin_x
        };
        let measured_widths: Vec<f32> = self
            .segments
            .iter()
            .map(|seg| {
                let text_w = estimate_segment_label_width_dip(&seg.label, font_pt);
                let icon_w = if seg.icon.is_some() {
                    ic_size + if seg.label.is_empty() { 0.0 } else { 5.0 }
                } else {
                    0.0
                };
                (text_w + icon_w + cell_px * 2.0).max(24.0)
            })
            .collect();
        let min_w = measured_widths.iter().copied().fold(f32::INFINITY, f32::min);
        let max_w = measured_widths.iter().copied().fold(0.0_f32, f32::max);
        // Use proportional layout whenever labels differ meaningfully in width so longer labels
        // never wrap/squeeze while hit-testing & indicator springs read the exact same box cache.
        let use_proportional = n > 1 && max_w > min_w * 1.18;

        let mut root = row()
            .role(if self.as_tabs { "tablist" } else { "radiogroup" })
            .orientation(Orientation::Horizontal)
            .focus_group()
            .h(h)
            .radius(resolved_track_r)
            .fill(track_fill)
            .disabled(all_disabled);
        if !use_proportional {
            root = root.equal_columns(n);
        }
        if !is_full_capsule {
            root = root.continuous_corners();
        }

        if eff_theme.high_contrast || eff_theme.reduce_transparency {
            let track_border = if eff_theme.dark {
                Color::WHITE.alpha(if eff_theme.high_contrast { 0.42 } else { 0.22 })
            } else {
                Color::BLACK.alpha(if eff_theme.high_contrast { 0.36 } else { 0.18 })
            };
            root = root.border(eff_theme.hairline_dip(), track_border);
        }

        let key_for_tracker = self.key.clone();
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(l) = self.label {
            root = root.label(l);
        }
        if let Some(w) = self.width {
            root = root.w(w);
        } else if self.fill_width {
            root = root.w_full();
        } else {
            root = root.w_fit();
        }

        let active_sel = match self.mode {
            SegmentedMode::Selectable => self.selected.filter(|&idx| idx < self.segments.len()),
            SegmentedMode::Action => None,
        };

        // Also detect forced per-segment `Hover` state for separator hiding in static galleries.
        let forced_hovered = self.hovered.or_else(|| {
            self.segments
                .iter()
                .position(|seg| seg.state == Some(ControlState::Hover))
        });

        let sep_count = n.saturating_sub(1);
        let sep_tracker = cached_seg_tracker(
            key_for_tracker.as_deref(),
            sep_count,
            &measured_widths,
            active_sel,
            forced_hovered,
            self.scrubbing,
        );
        sep_tracker.sync(active_sel, forced_hovered, self.scrubbing, eff_theme.reduce_motion);

        // Wire live track origin & width into `SegmentedLayoutCache` so every segment's `[x, width]`
        // and Press-and-Scrub bounds resolve accurately in track-local coordinates.
        let total_width_hint = self
            .width
            .unwrap_or_else(|| measured_widths.iter().sum::<f32>().max(n as f32 * 24.0));
        let track_layout_needed =
            use_proportional || (self.mode == SegmentedMode::Selectable && !all_disabled);
        if track_layout_needed {
            let tr_track = Arc::clone(&sep_tracker);
            root = root.on_layout_any(move |rect: [f32; 4], tx: &mut Tx| {
                tr_track.record_track_rect(rect[0], rect[2]);
                tx.live_only();
            });
        }

        let proportional_sel_box = active_sel.and_then(|sel| {
            if !use_proportional {
                return None;
            }
            if let Some(cached) = sep_tracker.cached_box(sel) {
                return Some((cached.x, cached.width));
            }
            // Frame-0 fallback directly from proportional text-measured widths (scaled to explicit width if set).
            let sum_w: f32 = measured_widths.iter().sum::<f32>().max(1.0);
            let scale = self.width.map_or(1.0, |tw| tw / sum_w);
            let x: f32 = measured_widths[..sel].iter().sum::<f32>() * scale;
            let w = measured_widths[sel] * scale;
            Some((x, w))
        });

        let sel_disabled = all_disabled
            || active_sel
                .and_then(|idx| {
                    if idx < self.segments.len() {
                        Some(self.segments[idx].disabled)
                    } else {
                        None
                    }
                })
                .unwrap_or(false);
        let sel_pressed = eff_state == ControlState::Pressed
            || active_sel
                .and_then(|idx| {
                    if idx < self.segments.len() {
                        Some(self.segments[idx].state == Some(ControlState::Pressed))
                    } else {
                        None
                    }
                })
                .unwrap_or(false);
        let use_accent_pill = self.window_active && self.style == SegmentedStyle::Accent;
        let use_elevated_pill = self.window_active && self.style == SegmentedStyle::Elevated;
        let over_glass = eff_theme.context == SurfaceContext::OverGlass;
        let lens_active = self.scrub_lens_presence > 0.01 && !all_disabled;

        if let Some(sel) = active_sel {
            let resolved_indicator_rect = self.scrub_indicator_rect.or(proportional_sel_box);
            if lens_active {
                let mut pill = el()
                    .key("indicator")
                    .h(h)
                    .token_motion(glide)
                    .a11y_hidden();
                if let Some((rx, rw)) = resolved_indicator_rect {
                    pill = pill.absolute(rx, 0.0).w(rw);
                } else {
                    pill = pill.grid_cell(sel);
                }
                pill = apply_magnify_lens_for_component(
                    pill,
                    &eff_theme,
                    OpticalComponentKind::Segmented,
                    resolved_track_r,
                    self.scrub_lens_presence,
                    true,
                    [1.0, 1.0, 0.0, 0.0],
                );
                root = root.child(pill);
            } else if use_elevated_pill {
                // macOS 27 standard elevated segmented capsule: crisp inset white (Light) or
                // neutral translucent light-grey `rgba(255,255,255,0.20)` + micro-shadow + 0.5pt
                // top inner highlight (Dark) — never glaring solid blue.
                let inset = if sz == ControlSize::Mini { 1.0 } else { 1.5 };
                let pill_h = (h - inset * 2.0).max(8.0);
                let pill_r = if is_full_capsule {
                    pill_h * 0.5
                } else {
                    (resolved_track_r - inset).max(2.0)
                };
                let mut inner_pill = el()
                    .key("indicator")
                    .w_full()
                    .h(pill_h)
                    .radius(pill_r)
                    .token_motion(glide)
                    .a11y_hidden();
                if !is_full_capsule {
                    inner_pill = inner_pill.continuous_corners();
                }

                if eff_theme.reduce_transparency {
                    let (fill_c, rim_c) = if eff_theme.dark {
                        (srgb_rgba(92, 96, 108, 0.98), Color::WHITE.alpha(0.32))
                    } else {
                        (Color::WHITE, Color::BLACK.alpha(0.24))
                    };
                    inner_pill = inner_pill
                        .fill(fill_c)
                        .border(eff_theme.hairline_dip(), rim_c);
                } else if eff_theme.dark {
                    let fill_c = if sel_pressed {
                        srgb_rgba(255, 255, 255, 0.26)
                    } else {
                        srgb_rgba(255, 255, 255, 0.20)
                    };
                    inner_pill = inner_pill
                        .fill(fill_c)
                        .border_gradient(
                            0.5,
                            Color::WHITE.alpha(0.30),
                            Color::WHITE.alpha(0.06),
                        )
                        .box_shadow(Shadow {
                            x: 0.0,
                            y: 1.0,
                            blur: 3.5,
                            spread: 0.0,
                            color: Color::BLACK.alpha(0.28),
                            inset: false,
                        });
                } else {
                    let fill_c = if sel_pressed {
                        srgb_rgba(244, 245, 248, 0.99)
                    } else {
                        srgb_rgba(255, 255, 255, 0.99)
                    };
                    inner_pill = inner_pill
                        .fill(fill_c)
                        .border(eff_theme.hairline_dip(), Color::BLACK.alpha(0.05))
                        .box_shadow(Shadow {
                            x: 0.0,
                            y: 1.0,
                            blur: 3.0,
                            spread: 0.0,
                            color: Color::BLACK.alpha(0.12),
                            inset: false,
                        })
                        .box_shadow(Shadow {
                            x: 0.0,
                            y: 0.5,
                            blur: 1.0,
                            spread: 0.0,
                            color: Color::BLACK.alpha(0.06),
                            inset: false,
                        });
                }
                if sel_disabled {
                    inner_pill = inner_pill.layer_opacity(0.45);
                }

                let mut slot = el()
                    .key("indicator-slot")
                    .h(h)
                    .padding(inset)
                    .token_motion(glide)
                    .a11y_hidden()
                    .child(inner_pill);
                if let Some((rx, rw)) = resolved_indicator_rect {
                    slot = slot.absolute(rx, 0.0).w(rw);
                } else {
                    slot = slot.grid_cell(sel);
                }
                root = root.child(slot);
            } else {
                let mut pill = el()
                    .key("indicator")
                    .h(h)
                    .radius(resolved_track_r)
                    .token_motion(glide)
                    .a11y_hidden();
                if !is_full_capsule {
                    pill = pill.continuous_corners();
                }

                if let Some((rx, rw)) = resolved_indicator_rect {
                    pill = pill.absolute(rx, 0.0).w(rw);
                } else {
                    pill = pill.grid_cell(sel);
                }

                if use_accent_pill {
                    if over_glass {
                        let vib_accent = eff_theme.accent_vibrant();
                        let blend = if eff_theme.dark {
                            FigmaBlendMode::LinearDodge
                        } else {
                            FigmaBlendMode::LinearBurn
                        };
                        let fill_c = if sel_pressed {
                            if eff_theme.dark {
                                blend_srgb_over(
                                    vib_accent,
                                    Color::WHITE.alpha(0.1412),
                                    FigmaBlendMode::Normal,
                                )
                            } else {
                                blend_srgb_over(
                                    vib_accent,
                                    Color::BLACK.alpha(0.1490),
                                    FigmaBlendMode::Normal,
                                )
                            }
                        } else {
                            vib_accent
                        };
                        pill = apply_vibrant_blend(pill, &eff_theme, fill_c, blend);
                    } else {
                        let accent = eff_theme.accent_color();
                        let pill_fill = if eff_theme.dark {
                            let a = if sel_pressed { 0.1412 } else { 0.0392 };
                            blend_srgb_over(accent, Color::WHITE.alpha(a), FigmaBlendMode::Normal)
                        } else {
                            let a = if sel_pressed { 0.1490 } else { 0.0314 };
                            blend_srgb_over(accent, Color::BLACK.alpha(a), FigmaBlendMode::Normal)
                        };
                        pill = pill.fill(pill_fill);
                    }
                    if sel_disabled {
                        pill = pill.layer_opacity(0.45);
                    }
                } else {
                    // Inactive window selected segment (`498:11562`, `T3-P1-07`): full-height `0.10`, no shadow.
                    pill = pill.fill(palette.fill_primary);
                    if sel_disabled {
                        pill = pill.layer_opacity(0.45);
                    }
                }
                root = root.child(pill);
            }
        }

        let seg_role = if self.as_tabs { "tab" } else { "radio" };
        // Official `_Separator` (`4346:9185`, `T3-P2-01`): fixed `1.0pt` width, `Labels/Tertiary` (`0.25`).
        let sep_color = palette.label_tertiary;
        let sep_y = (h - sep_h) * 0.5;
        let hover_c = hover_overlay_color(&eff_theme);
        let press_c = press_overlay_color(&eff_theme);
        let scrubbing_for_cb = self.scrubbing;
        let reduce_motion_for_cb = eff_theme.reduce_motion;
        let live_scrub_enabled = self.mode == SegmentedMode::Selectable
            && eff_state == ControlState::Rest
            && !all_disabled
            && !lens_active
            && active_sel.is_some();
        let on_scrub_bind = self.on_scrub_bind;

        for (i, seg_meta) in self.segments.into_iter().enumerate() {
            let seg_state = if all_disabled || seg_meta.disabled {
                ControlState::Disabled
            } else {
                seg_meta.state.unwrap_or(eff_state)
            };
            let seg_enabled = seg_state != ControlState::Disabled;
            let is_sel = active_sel == Some(i);
            let fg = if !seg_enabled {
                if is_sel && use_accent_pill {
                    Color::WHITE.alpha(0.60)
                } else {
                    palette.label_tertiary
                }
            } else if is_sel && use_accent_pill && !lens_active {
                if eff_theme.accent == MacAccent::Yellow && !eff_theme.high_contrast {
                    srgb_rgba(24, 24, 24, 0.92)
                } else {
                    Color::WHITE
                }
            } else if is_sel && use_elevated_pill && !lens_active && eff_theme.dark {
                Color::WHITE
            } else {
                // Official `498:4497` (`T3-P2-01`): direct `Labels/Primary` (`0.85`), NO secondary alpha multiply.
                palette.label_primary
            };

            // Official `498:4491` (`T3-P1-07`): selected segment weight `500.0` (SF Pro Medium, not 600).
            let font = TextStyle::new(font_pt, if is_sel { 500.0 } else { 510.0 });
            let seg_key = match &key_for_tracker {
                Some(prefix) => format!("{prefix}-segment-{i}"),
                None => format!("segment-{i}"),
            };
            let mut seg = row()
                .key(seg_key)
                .role(seg_role)
                .position_in_set(i + 1, n)
                .focusable(seg_enabled)
                .focus_selected(is_sel)
                .disabled(!seg_enabled)
                .min_w(0.0)
                .h(h)
                .px(cell_px)
                .gap(5.0)
                .center()
                .radius(resolved_track_r)
                .token_motion(glide);
            if use_proportional {
                let mw = measured_widths[i];
                if self.width.is_some() || self.fill_width {
                    seg = seg.grow(mw).shrink();
                } else {
                    seg = seg.w_fit().min_w(mw);
                }
                let tr_seg = Arc::clone(&sep_tracker);
                seg = seg.on_layout_any(move |rect: [f32; 4], tx: &mut Tx| {
                    let changed = tr_seg.record_segment(i, rect[0], rect[2]);
                    if !changed {
                        tx.live_only();
                    }
                });
            } else {
                seg = seg.grid_cell(i);
            }

            if !seg_meta.label.is_empty() {
                seg = seg.label(seg_meta.label.clone());
            } else if let Some(h_txt) = &seg_meta.help {
                seg = seg.label(h_txt.clone());
            }
            if let Some(h_txt) = seg_meta.help {
                seg = seg.help(h_txt);
            }

            if !is_sel {
                if seg_state == ControlState::Hover {
                    seg = seg.fill(hover_c);
                } else if seg_state == ControlState::Pressed {
                    seg = seg.fill(press_c);
                } else if seg_state == ControlState::Rest && seg_enabled {
                    seg = seg.hover(hover_c).press(press_c);
                }
            }
            seg = apply_focus_ring_state(
                seg,
                seg_state == ControlState::Focus,
                Some(resolved_track_r),
                &eff_theme,
            );

            if let Some(ic) = seg_meta.icon {
                seg = seg.child(icon(ic, ic_size).key("icon").color(fg).a11y_hidden());
            }
            if !seg_meta.label.is_empty() {
                seg = seg.child(
                    text(seg_meta.label)
                        .key("label")
                        .font(font)
                        .color(fg)
                        .truncate()
                        .a11y_hidden(),
                );
            }

            // Live hover auto-fades BOTH left (`i - 1`) and right (`i`) neighboring separators to 0.0!
            if seg_enabled && forced_hovered.is_none() && sep_count > 0 {
                let tracker_cb = Arc::clone(&sep_tracker);
                seg = seg.on_hover_change_any(move |entered: bool, tx: &mut Tx| {
                    tracker_cb.set_hover(
                        i,
                        entered,
                        active_sel,
                        scrubbing_for_cb,
                        reduce_motion_for_cb,
                    );
                    tx.live_only();
                });
            }

            if i + 1 < n {
                let show_sep = Self::is_separator_visible_with_hover(
                    active_sel,
                    forced_hovered,
                    self.scrubbing,
                    i,
                );
                let mut sep = el()
                    .key(format!("separator-{i}"))
                    .size(1.0, sep_h)
                    .pin(None, Some(sep_y), Some(0.0), None)
                    .fill(sep_color)
                    .a11y_hidden();
                if i < sep_tracker.seps.len() {
                    sep = sep.live_opacity(sep_tracker.seps[i].smooth(sep_fade_spring));
                } else {
                    sep = sep
                        .opacity(if show_sep { 1.0 } else { 0.0 })
                        .opacity_motion(sep_fade_anim);
                }
                seg = seg.child(sep);
            }

            if let Some(cb) = &self.on_select {
                let acts = cb(i);
                seg = acts.apply(seg, seg_enabled);
            }
            if live_scrub_enabled && is_sel && seg_enabled {
                let env = SegScrubEnv {
                    seg_count: n,
                    use_proportional,
                    sel_idx: i,
                    track_h: h,
                    reduce_motion: reduce_motion_for_cb,
                    velocity_stretch: seg_phys.velocity_stretch,
                    lens_expand_scale: seg_phys.lens_expand_scale,
                    rubber_limit: seg_phys.rubber_limit,
                    rubber_coeff: seg_phys.rubber_coeff,
                    total_width_hint,
                };
                if let Some(bind) = &on_scrub_bind {
                    seg = bind(seg, Arc::clone(&sep_tracker), env);
                } else {
                    let tr_drag = Arc::clone(&sep_tracker);
                    seg = seg.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                        let _ = step_segmented_scrub_live(&tr_drag, env, d, tx);
                    });
                }
            }
            root = root.child(seg);
        }

        if live_scrub_enabled
            && let Some(sel_idx) = active_sel
        {
            let rects = sep_tracker.resolved_rects(n, use_proportional, total_width_hint);
            let (rx, rw) = rects.get(sel_idx).copied().unwrap_or((0.0, 48.0));
            let rest_rect = [rx, 0.0, rw, h];
            sep_tracker.sync_scrub_rest(rest_rect, eff_theme.reduce_motion);
            let scrub_lens = apply_magnify_lens_for_component(
                el().key("scrub-lens")
                    .size(rw, h)
                    .absolute(rx, 0.0)
                    .token_motion(jelly_spring)
                    .a11y_hidden(),
                &eff_theme,
                OpticalComponentKind::Segmented,
                resolved_track_r,
                1.0,
                true,
                [1.0, 1.0, 0.0, 0.0],
            )
            .live_rect(sep_tracker.scrub_lens_rect.smooth(jelly_spring))
            .live_opacity(sep_tracker.scrub_lens_opacity.smooth(lens_spring));
            root = root.child(scrub_lens);
        }

        let _ = slice_at(&[0usize], 0);
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime, col};

    #[derive(Default)]
    struct App {
        selected: usize,
        actions: Vec<usize>,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn adjacent_separators_auto_hide_around_selected_hovered_and_scrubbed_segments() {
        assert!(!MacSegmentedControl::is_separator_visible(Some(0), 0));
        assert!(MacSegmentedControl::is_separator_visible(Some(0), 1));
        assert!(MacSegmentedControl::is_separator_visible(Some(0), 2));

        assert!(!MacSegmentedControl::is_separator_visible(Some(1), 0));
        assert!(!MacSegmentedControl::is_separator_visible(Some(1), 1));
        assert!(MacSegmentedControl::is_separator_visible(Some(1), 2));

        assert!(MacSegmentedControl::is_separator_visible(None, 0));
        assert!(MacSegmentedControl::is_separator_visible(None, 1));

        // Hovering or scrubbing segment 2 hides separators 1 and 2 (`interactions.md` §1.4).
        assert!(!MacSegmentedControl::is_separator_visible_with_hover(
            Some(0),
            Some(2),
            None,
            1
        ));
        assert!(!MacSegmentedControl::is_separator_visible_with_hover(
            Some(0),
            Some(2),
            None,
            2
        ));
        assert!(!MacSegmentedControl::is_separator_visible_with_hover(
            Some(0),
            None,
            Some(3),
            2
        ));
    }

    #[test]
    fn light_track_is_translucent_and_overglass_selected_is_full_height() {
        let light = MacTheme::light();
        let track = MacSegmentedControl::resolved_track_fill(&light);
        // `#000@0.02 + #000@0.08` -> alpha = 0.0984 (NOT opaque #E5E5EA@0.92).
        assert!((track.a - 0.0984).abs() < 1e-3, "expected ~0.0984, got {}", track.a);

        // Reduce Transparency switches track to >= 0.95 opaque matte.
        let rt_light = MacTheme::light().with_reduce_transparency(true);
        assert!(MacSegmentedControl::resolved_track_fill(&rt_light).a >= 0.95);

        fn view(_: &App, _: &mut Cx<App>) -> El {
            let og = MacTheme::dark().over_glass();
            let inactive = MacTheme::light();
            col()
                .gap(8.0)
                .child(
                    MacSegmentedControl::new(&["One", "Two", "Three"], Some(1))
                        .key("seg-og")
                        .style(SegmentedStyle::Accent)
                        .width(210.0)
                        .build(&og),
                )
                .child(
                    MacSegmentedControl::new(&["A", "B", "C"], Some(0))
                        .key("seg-inact")
                        .style(SegmentedStyle::Accent)
                        .window_active(false)
                        .width(180.0)
                        .build(&inactive),
                )
                .child(
                    MacSegmentedControl::new(&["Side", "Onion", "Diff"], Some(1))
                        .key("seg-elev")
                        .width(210.0)
                        .build(&inactive),
                )
        }

        let mut rt = Runtime::new(App::default(), view, (260.0, 140.0), Env::new(true, 1.5));
        rt.frame(0.0);
        let seg_og = rect_of(&rt, "seg-og");
        let seg_inact = rect_of(&rt, "seg-inact");
        let seg_elev = rect_of(&rt, "seg-elev");
        // Accent Over-Glass & Inactive indicators are flush full-height (`24.0pt`), while
        // default `Elevated` indicator is cleanly inset (`24.0 - 3.0 = 21.0pt`).
        let indicators: Vec<[f32; 4]> = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("indicator"))
            .map(|e| e.rect)
            .collect();
        assert_eq!(indicators.len(), 3);
        assert!((indicators[0][3] - seg_og[3]).abs() < 0.1);
        assert!((indicators[1][3] - seg_inact[3]).abs() < 0.1);
        assert!((indicators[2][3] - (seg_elev[3] - 3.0)).abs() < 0.25);
    }

    #[test]
    fn press_and_scrub_roaming_lens_rubber_bands_and_snaps_to_max_overlap() {
        let segs = [(0.0, 60.0), (60.0, 60.0), (120.0, 60.0)];
        let mut scrub = MacSegmentedScrubState::new(0.0, 60.0);
        scrub.begin_press([30.0, 12.0], Some(0), &segs, false);
        assert!(scrub.is_scrubbing());

        // Step lens liquefaction (`active_spring -> 1.0`).
        for _ in 0..20 {
            scrub.step(1.0 / 60.0, false);
        }
        assert!(scrub.lens_presence() > 0.8);

        // Scrub past right edge -> rubber-band damped past 120.0 but bounded.
        scrub.update_pointer([260.0, 12.0], false, &segs, false);
        for _ in 0..20 {
            scrub.step(1.0 / 60.0, false);
        }
        let (rx, _) = scrub.indicator_rect();
        assert!(rx > 120.0 && rx < 120.0 + 180.0 * RUBBER_BAND_CONTROL_LIMIT + 1.0);
        assert_eq!(scrub.active_segment(), Some(2));

        // Release snaps to segment 2 and collapses MagnifyLens.
        let (outcome, chosen) = scrub.end_press([150.0, 12.0], true, &segs, false);
        assert_eq!(outcome, PointerEndOutcome::DragEnded);
        assert_eq!(chosen, Some(2));
        assert!(!scrub.is_scrubbing());
        for _ in 0..60 {
            scrub.step(1.0 / 60.0, false);
        }
        assert!((scrub.indicator_rect().0 - 120.0).abs() < 0.5);
        assert!(scrub.lens_presence() < 0.01);
        assert!(!scrub.is_animating());
    }

    #[test]
    fn selectable_and_action_modes_handle_clicks() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            col()
                .gap(8.0)
                .child(
                    MacSegmentedControl::new(&["List", "Grid", "Column", "Gallery"], Some(s.selected))
                        .key("seg-sel")
                        .width(240.0)
                        .on_select(|s: &mut App, idx| s.selected = idx)
                        .build(&th),
                )
                .child(
                    MacSegmentedControl::new(&["Back", "Forward"], None)
                        .key("seg-act")
                        .mode(SegmentedMode::Action)
                        .width(120.0)
                        .on_select(|s: &mut App, idx| s.actions.push(idx))
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 120.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let sr = rect_of(&rt, "seg-sel");
        // Click 3rd segment (index 2).
        rt.pointer_down(sr[0] + sr[2] * 0.65, sr[1] + sr[3] * 0.5);
        rt.pointer_up(sr[0] + sr[2] * 0.65, sr[1] + sr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected, 2);

        let ar = rect_of(&rt, "seg-act");
        rt.pointer_down(ar[0] + ar[2] * 0.75, ar[1] + ar[3] * 0.5);
        rt.pointer_up(ar[0] + ar[2] * 0.75, ar[1] + ar[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.actions, vec![1]);

        // Verify keyed segmented controls emit disambiguated `{key}-segment-{i}` child keys.
        let elems = rt.elements();
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-sel-segment-0")));
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-sel-segment-3")));
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("seg-act-segment-1")));
    }
}
