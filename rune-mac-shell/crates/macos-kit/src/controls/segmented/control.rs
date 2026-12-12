//! `MacSegment` and `MacSegmentedControl` declarative builders.

use std::rc::Rc;
use std::sync::Arc;

use rune::{Color, Drag, El, Icon, Orientation, Tx, row};

use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, over_color, srgb_rgba};
use crate::tokens::sizes::ControlSize;

use crate::controls::{ControlActs, effective_state, resolved_theme, slice_at};

use super::render::{
    BindSegScrubFn, IndicatorArgs, SegmentItemArgs, build_scrub_lens_overlay, build_segment_item,
    build_segmented_indicator, create_synced_sep_tracker, resolve_segmented_metrics,
};
use super::{
    MacSegmentedScrubState, SegScrubEnv, SegmentedMode, SegmentedSeparatorTracker, SegmentedStyle,
    step_segmented_scrub_live,
};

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

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let all_disabled = eff_state == ControlState::Disabled;
        let metrics = resolve_segmented_metrics(
            &self.segments,
            self.width,
            self.fill_width,
            &eff_theme,
        );

        let key_for_tracker = self.key.clone();
        let mut root = self.build_track_root(all_disabled, &metrics, &eff_theme);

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

        let sep_tracker = create_synced_sep_tracker(
            key_for_tracker.as_deref(),
            &metrics,
            active_sel,
            forced_hovered,
            self.scrubbing,
            eff_theme.reduce_motion,
        );

        // Wire live track origin & width into `SegmentedLayoutCache` so every segment's `[x, width]`
        // and Press-and-Scrub bounds resolve accurately in track-local coordinates.
        if metrics.use_proportional || (self.mode == SegmentedMode::Selectable && !all_disabled) {
            let tr_track = Arc::clone(&sep_tracker);
            root = root.on_layout_any(move |rect: [f32; 4], tx: &mut Tx| {
                tr_track.record_track_rect(rect[0], rect[2]);
                tx.live_only();
            });
        }

        let (proportional_sel_box, flex_fill_unmeasured) = resolve_proportional_sel_box(
            active_sel,
            &metrics,
            &sep_tracker,
            self.width,
            self.fill_width,
        );
        let snap_indicator = self.scrub_indicator_rect.is_none() && sep_tracker.take_indicator_snap();

        let sel_disabled = all_disabled
            || active_sel
                .and_then(|idx| self.segments.get(idx).map(|s| s.disabled))
                .unwrap_or(false);
        let sel_pressed = eff_state == ControlState::Pressed
            || active_sel
                .and_then(|idx| self.segments.get(idx).map(|s| s.state == Some(ControlState::Pressed)))
                .unwrap_or(false);
        let use_accent_pill = self.window_active && self.style == SegmentedStyle::Accent;
        let use_elevated_pill = self.window_active && self.style == SegmentedStyle::Elevated;
        let lens_active = self.scrub_lens_presence > 0.01 && !all_disabled;

        let embed_frame0_in_selected =
            self.scrub_indicator_rect.is_none() && flex_fill_unmeasured;
        let mut frame0_embedded_ind = if let Some(sel) = active_sel {
            let ind_el = build_segmented_indicator(&IndicatorArgs {
                sel,
                resolved_rect: self.scrub_indicator_rect.or(proportional_sel_box),
                flex_fill_unmeasured: embed_frame0_in_selected,
                snap_indicator,
                sel_disabled,
                sel_pressed,
                use_accent_pill,
                use_elevated_pill,
                lens_active,
                scrub_lens_presence: self.scrub_lens_presence,
                metrics: &metrics,
                theme: &eff_theme,
            });
            if embed_frame0_in_selected {
                Some(ind_el)
            } else {
                root = root.child(ind_el);
                None
            }
        } else {
            None
        };

        let live_scrub_enabled = self.mode == SegmentedMode::Selectable
            && eff_state == ControlState::Rest
            && !all_disabled
            && !lens_active
            && active_sel.is_some();
        let has_explicit_width = self.width.is_some() || self.fill_width;

        for (idx, seg_meta) in self.segments.into_iter().enumerate() {
            let embedded_ind = if active_sel == Some(idx) {
                frame0_embedded_ind.take()
            } else {
                None
            };
            let item_args = SegmentItemArgs {
                idx,
                eff_state,
                all_disabled,
                active_sel,
                forced_hovered,
                scrubbing: self.scrubbing,
                use_accent_pill,
                use_elevated_pill,
                lens_active,
                live_scrub_enabled,
                has_explicit_width,
                key_prefix: key_for_tracker.as_deref(),
                sep_tracker: &sep_tracker,
                on_select: self.on_select.as_ref(),
                on_scrub_bind: self.on_scrub_bind.as_ref(),
                metrics: &metrics,
                theme: &eff_theme,
            };
            root = root.child(build_segment_item(
                &item_args,
                seg_meta,
                self.as_tabs,
                embedded_ind,
            ));
        }

        if live_scrub_enabled
            && let Some(sel_idx) = active_sel
        {
            root = root.child(build_scrub_lens_overlay(
                &sep_tracker,
                &metrics,
                sel_idx,
                &eff_theme,
            ));
        }

        let _ = slice_at(&[0usize], 0);
        root
    }

    fn build_track_root(
        &self,
        all_disabled: bool,
        metrics: &super::render::SegmentedMetrics,
        eff_theme: &MacTheme,
    ) -> El {
        let mut root = row()
            .role(if self.as_tabs { "tablist" } else { "radiogroup" })
            .orientation(Orientation::Horizontal)
            .focus_group()
            .h(metrics.h)
            .radius(metrics.resolved_track_r)
            .fill(metrics.track_fill)
            .disabled(all_disabled);
        if !metrics.use_proportional {
            root = root.equal_columns(metrics.n);
        }
        if !metrics.is_full_capsule {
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
        if let Some(ref k) = self.key {
            root = root.key(k.clone());
        }
        if let Some(ref l) = self.label {
            root = root.label(l.clone());
        }
        if let Some(w) = self.width {
            root.w(w)
        } else if self.fill_width {
            root.w_full()
        } else {
            root.w_fit()
        }
    }
}

fn resolve_proportional_sel_box(
    active_sel: Option<usize>,
    metrics: &super::render::SegmentedMetrics,
    sep_tracker: &super::layout_cache::SegmentedSeparatorTracker,
    width: Option<f32>,
    fill_width: bool,
) -> (Option<(f32, f32)>, bool) {
    let Some(sel) = active_sel else {
        return (None, false);
    };
    if !metrics.use_proportional {
        return (None, false);
    }
    if let Some(cached) = sep_tracker.cached_box(sel) {
        return (Some((cached.x, cached.width)), false);
    }
    if fill_width && width.is_none() {
        return (None, true);
    }
    let sum_w: f32 = metrics.measured_widths.iter().sum::<f32>().max(1.0);
    let scale = width.map_or(1.0, |tw| tw / sum_w);
    let x: f32 = metrics.measured_widths[..sel].iter().sum::<f32>() * scale;
    (Some((x, metrics.measured_widths[sel] * scale)), false)
}
