use std::rc::Rc;
use std::sync::Arc;

use rune::{El, ScrollFade, ScrollPos, ScrollSpec, col};

use crate::theme::MacTheme;
use crate::tokens::glass::{SCROLL_EDGE_SOFT_FEATHER_DIP, ScrollEdgeStyle};
use crate::tokens::sizes::SCROLLBAR_TRACK_WIDTH_DIP;

use super::controller::{MacScrollAxes, MacScrollbarAxis};
use super::geometry::{OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP, SCROLL_INNER_CLIP_INSET_DIP};
use super::track::build_scrollbar_track;
use super::tracker::{MacScrollState, cached_scroll_tracker};

/// macOS 27 scrollable container pairing Rune's native [`ScrollSpec`] viewport,
/// [`ScrollEdgeStyle`] (`Soft` `18pt` in-viewport feather vs `Hard` strict concentric rounded
/// hard clip with zero blur overlays), optional inner-wall concentric rounded clipping
/// `(box.x + 1, box.y + 1, box.w - 2, box.h - 2, r - 1)`, and interactive vertical and/or
/// horizontal `12pt` [`MacScrollbar`]s with `3.0 DIP` edge and `4.0 DIP` end safe margins.
pub struct MacScrollArea {
    key: String,
    content: El,
    state: Option<MacScrollState>,
    axes: MacScrollAxes,
    edge_style: ScrollEdgeStyle,
    stick_bottom: bool,
    reserve_gutter: bool,
    show_scrollbar: bool,
    auto_hide: bool,
    width: Option<f32>,
    height: Option<f32>,
    max_height: Option<f32>,
    grow: Option<f32>,
    corner_radius: Option<f32>,
    inner_clip_inset: Option<f32>,
    scrollbar_top_inset: f32,
    on_scroll: Option<Rc<dyn Fn(ScrollPos)>>,
}

impl MacScrollArea {
    /// Creates a vertical scroll area wrapping `content` under `key`.
    pub fn new(key: impl Into<String>, content: El) -> Self {
        Self {
            key: key.into(),
            content,
            state: None,
            axes: MacScrollAxes::Vertical,
            edge_style: ScrollEdgeStyle::Soft,
            stick_bottom: false,
            reserve_gutter: true,
            show_scrollbar: true,
            auto_hide: false,
            width: None,
            height: None,
            max_height: None,
            grow: None,
            corner_radius: None,
            inner_clip_inset: None,
            scrollbar_top_inset: 0.0,
            on_scroll: None,
        }
    }

    /// Attaches an explicit [`MacScrollState`] handle for inspecting offsets or sharing state.
    pub fn state(mut self, state: &MacScrollState) -> Self {
        self.state = Some(state.clone());
        self
    }

    /// Configures scrolling along `Vertical` (default), `Horizontal`, or `Both` axes.
    pub fn axes(mut self, axes: MacScrollAxes) -> Self {
        self.axes = axes;
        self
    }

    /// Chooses `Soft` (`ScrollFade::feather(18.0)` inside the viewport) or `Hard` (strict
    /// concentric rounded hard clip with 100% disabled fade masks and edge blur bars).
    pub fn edge_style(mut self, style: ScrollEdgeStyle) -> Self {
        self.edge_style = style;
        self
    }

    /// Follows content growth at the bottom (`ScrollSpec::stick_bottom`).
    pub fn stick_bottom(mut self, stick: bool) -> Self {
        self.stick_bottom = stick;
        self
    }

    /// Reserves `SCROLLBAR_TRACK_WIDTH_DIP + OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP` (`15pt`) trailing
    /// padding inside the viewport so the overlay scrollbar thumb never covers row content.
    pub fn reserve_gutter(mut self, reserve: bool) -> Self {
        self.reserve_gutter = reserve;
        self
    }

    /// Shows or hides the interactive edge [`MacScrollbar`]s.
    pub fn show_scrollbar(mut self, show: bool) -> Self {
        self.show_scrollbar = show;
        self
    }

    /// Enables `750ms` idle auto-hide (`Hidden <-> OverlayThin <-> HoverExpanded`).
    pub fn auto_hide(mut self, auto_hide: bool) -> Self {
        self.auto_hide = auto_hide;
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.width = Some(width.max(0.0));
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.height = Some(height.max(0.0));
        self
    }

    pub fn size(self, width: f32, height: f32) -> Self {
        self.w(width).h(height)
    }

    pub fn max_h(mut self, max_height: f32) -> Self {
        self.max_height = Some(max_height.max(0.0));
        self
    }

    pub fn grow(mut self, factor: f32) -> Self {
        self.grow = Some(factor.max(0.0));
        self
    }

    /// Configures the outer container's corner radius (in DIPs) so scrolled content, soft edge
    /// feathering, and overlay scrollbars are strictly clipped inside the concentric inner-wall
    /// continuous rounded rectangle `(box.x + inset, box.y + inset, box.w - 2*inset, box.h - 2*inset, r - inset)`
    /// (default `inset = 1.0 DIP`).
    pub fn corner_radius(mut self, radius_dip: f32) -> Self {
        if radius_dip.is_finite() && radius_dip > 0.0 {
            self.corner_radius = Some(radius_dip);
        } else {
            self.corner_radius = None;
        }
        self
    }

    /// Overrides the inner-wall clip inset (in DIPs). Defaults to `SCROLL_INNER_CLIP_INSET_DIP`
    /// (`1.0 DIP`) when [`Self::corner_radius`] is set, or `0.0 DIP` for frameless scroll areas.
    pub fn inner_clip_inset(mut self, inset_dip: f32) -> Self {
        self.inner_clip_inset = if inset_dip.is_finite() {
            Some(inset_dip.max(0.0))
        } else {
            Some(0.0)
        };
        self
    }

    /// Retained builder compatibility no-op: `ScrollEdgeStyle::Hard` ("清晰边缘") performs crisp
    /// concentric rounded viewport hard clipping without painting floating blur bars.
    pub fn hard_edge_height(self, _height: f32) -> Self {
        self
    }

    /// Top inset (in DIPs) for the vertical overlay scrollbar when the scroll viewport extends
    /// underneath a floating translucent top toolbar for live scroll-under blur penetration.
    pub fn scrollbar_top_inset(mut self, inset_dip: f32) -> Self {
        self.scrollbar_top_inset = if inset_dip.is_finite() {
            inset_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// Chains a read-only scroll-offset observer invoked in-frame as the viewport scrolls.
    pub fn on_scroll_offset(mut self, f: impl Fn(ScrollPos) + 'static) -> Self {
        self.on_scroll = Some(Rc::new(f));
        self
    }


    pub fn build(self, theme: &MacTheme) -> El {
        let scroll_key = self.key.clone();
        let area_key = format!("{}-area", self.key);
        let clip_key = format!("{}-clip", self.key);
        let v_scrollbar_key = format!("{}-scrollbar", self.key);
        let h_scrollbar_key = format!("{}-scrollbar-x", self.key);
        let axes = self.axes;

        let clip_inset = self.inner_clip_inset.unwrap_or(if self.corner_radius.is_some() {
            SCROLL_INNER_CLIP_INSET_DIP
        } else {
            0.0
        });
        let inner_radius = self.corner_radius.map(|r| (r - clip_inset).max(0.0));

        let (viewport, overlay_reserve) = build_scroll_viewport(
            &scroll_key,
            axes,
            self.stick_bottom,
            self.show_scrollbar,
            self.reserve_gutter,
            self.edge_style,
            self.content,
        );

        let dims = ScrollHostDims {
            width: self.width,
            height: self.height,
            max_height: self.max_height,
            grow: self.grow,
        };
        let (outer_wrapper, host) =
            build_scroll_host_container(area_key, clip_key, dims, clip_inset, inner_radius);

        let corner_inset = if axes == MacScrollAxes::Both {
            overlay_reserve
        } else {
            0.0
        };
        let bind_params = ScrollBindParams {
            scroll_key,
            v_scrollbar_key,
            h_scrollbar_key,
            axes,
            auto_hide: self.auto_hide,
            show_scrollbar: self.show_scrollbar,
            corner_inset,
            v_top_inset: self.scrollbar_top_inset,
            theme: *theme,
            user_cb: self.on_scroll,
        };

        let host = if let Some(explicit) = self.state {
            mount_explicit_scroll_area(explicit, viewport, host, bind_params)
        } else {
            mount_cached_scroll_area(viewport, host, bind_params)
        };

        match outer_wrapper {
            Some(wrapper) => wrapper.child(host),
            None => host,
        }
    }
}

struct ScrollHostDims {
    width: Option<f32>,
    height: Option<f32>,
    max_height: Option<f32>,
    grow: Option<f32>,
}

struct ScrollBindParams {
    scroll_key: String,
    v_scrollbar_key: String,
    h_scrollbar_key: String,
    axes: MacScrollAxes,
    auto_hide: bool,
    show_scrollbar: bool,
    corner_inset: f32,
    v_top_inset: f32,
    theme: MacTheme,
    user_cb: Option<Rc<dyn Fn(ScrollPos)>>,
}

fn build_scroll_viewport(
    scroll_key: &str,
    axes: MacScrollAxes,
    stick_bottom: bool,
    show_scrollbar: bool,
    reserve_gutter: bool,
    edge_style: ScrollEdgeStyle,
    content: El,
) -> (El, f32) {
    let mut viewport = col()
        .key(scroll_key.to_owned())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0);
    viewport = match axes {
        MacScrollAxes::Vertical => viewport.scroll(ScrollSpec { stick_bottom }),
        MacScrollAxes::Horizontal => viewport.scroll_x(),
        MacScrollAxes::Both => viewport.scroll_xy(),
    };

    let overlay_reserve = SCROLLBAR_TRACK_WIDTH_DIP + OVERLAY_SCROLLBAR_EDGE_MARGIN_DIP;
    let gutter_right = if show_scrollbar && reserve_gutter && axes.has_vertical() {
        overlay_reserve
    } else {
        0.0
    };
    let gutter_bottom = if show_scrollbar && reserve_gutter && axes.has_horizontal() {
        overlay_reserve
    } else {
        0.0
    };
    if gutter_right > 0.0 {
        viewport = viewport.pr(gutter_right);
    }
    if gutter_bottom > 0.0 {
        viewport = viewport.pb(gutter_bottom);
    }

    // Completely decouple `ScrollEdgeStyle::Hard` ("清晰边缘") from `ScrollEdgeStyle::Soft`
    // ("柔和羽化"):
    // - `Soft`: uses Rune's native in-viewport `ScrollFade::feather(18.0)` constrained to the
    //   inner clip box, with zero external blur strips.
    // - `Hard`: 100% disables `ScrollFade` and any edge blur overlays, leaving a razor-clean
    //   inner-wall concentric rounded hard clip.
    if edge_style == ScrollEdgeStyle::Soft && axes.has_vertical() {
        viewport = viewport.scroll_fade(ScrollFade::feather(SCROLL_EDGE_SOFT_FEATHER_DIP));
    }
    (viewport.child(content), overlay_reserve)
}

fn build_scroll_host_container(
    area_key: String,
    clip_key: String,
    dims: ScrollHostDims,
    clip_inset: f32,
    inner_radius: Option<f32>,
) -> (Option<El>, El) {
    let mut outer = col().key(area_key).min_h(0.0).min_w(0.0);
    outer = match dims.width {
        Some(w) => outer.w(w),
        None => outer.w_full(),
    };
    if let Some(h) = dims.height {
        outer = outer.h(h);
    } else if let Some(g) = dims.grow {
        outer = outer.grow(g);
    } else {
        outer = outer.grow(1.0);
    }
    if let Some(mh) = dims.max_height {
        outer = outer.max_h(mh);
    }
    if clip_inset > 0.0 {
        outer = outer.padding(clip_inset);
    }

    // Build the direct host of `viewport` and overlay scrollbars: when rounded/inset clipping
    // is enabled, `clip_host` enforces `(box.x + inset, box.y + inset, box.w - 2*inset,
    // box.h - 2*inset, (r - inset).max(0))` with continuous squircle corners so 0 pixels of
    // scrolled content, feather mask, or scrollbar can escape the container inner wall.
    if inner_radius.is_some() || clip_inset > 0.0 {
        let mut inner = col()
            .key(clip_key)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0);
        if let Some(ir) = inner_radius {
            inner = inner.radius(ir).continuous_corners().clip_rounded(ir);
        }
        (Some(outer), inner)
    } else {
        (None, outer)
    }
}

fn mount_explicit_scroll_area(
    explicit: MacScrollState,
    mut viewport: El,
    mut host: El,
    p: ScrollBindParams,
) -> El {
    let tracker = Arc::clone(&explicit.inner);
    tracker.set_v_top_inset(p.v_top_inset);
    tracker.set_corner_inset(p.corner_inset);
    tracker.set_overlay_pinned(p.axes, p.show_scrollbar);
    tracker.set_auto_hide(p.auto_hide);
    tracker.set_theme(&p.theme);
    let vp_tracker = Arc::clone(&tracker);
    let user_cb = p.user_cb;
    viewport = viewport.on_scroll_offset(move |pos: ScrollPos| {
        vp_tracker.on_viewport_scroll(pos);
        if let Some(ref cb) = user_cb {
            cb(pos);
        }
    });
    host = host.child(viewport);
    if p.show_scrollbar {
        let theme_copy = p.theme;
        let scroll_key_for_path = p.scroll_key;
        let v_key = p.v_scrollbar_key;
        let h_key = p.h_scrollbar_key;
        let axes = p.axes;
        let corner_inset = p.corner_inset;
        let v_top_inset = p.v_top_inset;
        let track_tracker = Arc::clone(&tracker);
        host = host.bind_path(move |host_path, patch| {
            let target = rune::child_path(host_path, &scroll_key_for_path);
            if axes.has_vertical() {
                patch.child(build_scrollbar_track(
                    v_key.clone(),
                    target.clone(),
                    Arc::clone(&track_tracker),
                    &theme_copy,
                    MacScrollbarAxis::Vertical,
                    true,
                    corner_inset,
                    v_top_inset,
                ));
            }
            if axes.has_horizontal() {
                patch.child(build_scrollbar_track(
                    h_key.clone(),
                    target,
                    Arc::clone(&track_tracker),
                    &theme_copy,
                    MacScrollbarAxis::Horizontal,
                    true,
                    corner_inset,
                    0.0,
                ));
            }
        });
    }
    host
}

fn mount_cached_scroll_area(mut viewport: El, mut host: El, p: ScrollBindParams) -> El {
    let v_top_inset = p.v_top_inset;
    let corner_inset = p.corner_inset;
    let axes = p.axes;
    let show_scrollbar = p.show_scrollbar;
    let auto_hide = p.auto_hide;
    let vp_cb = p.user_cb;

    viewport = viewport.bind_path(move |vp_path, patch| {
        let host_path = vp_path.rsplit_once('/').map_or("", |(prefix, _)| prefix);
        let tracker = cached_scroll_tracker(host_path);
        tracker.set_v_top_inset(v_top_inset);
        tracker.set_corner_inset(corner_inset);
        tracker.set_overlay_pinned(axes, show_scrollbar);
        tracker.set_auto_hide(auto_hide);
        let cb = vp_cb.clone();
        patch.on_scroll_offset(move |pos: ScrollPos| {
            tracker.on_viewport_scroll(pos);
            if let Some(ref user) = cb {
                user(pos);
            }
        });
    });
    host = host.child(viewport);

    if show_scrollbar {
        let theme_copy = p.theme;
        let scroll_key_for_path = p.scroll_key;
        let v_key = p.v_scrollbar_key;
        let h_key = p.h_scrollbar_key;
        host = host.bind_path(move |host_path, patch| {
            let tracker = cached_scroll_tracker(host_path);
            tracker.set_v_top_inset(v_top_inset);
            tracker.set_corner_inset(corner_inset);
            tracker.set_overlay_pinned(axes, true);
            tracker.set_auto_hide(auto_hide);
            tracker.set_theme(&theme_copy);
            let target = rune::child_path(host_path, &scroll_key_for_path);
            if axes.has_vertical() {
                patch.child(build_scrollbar_track(
                    v_key.clone(),
                    target.clone(),
                    Arc::clone(&tracker),
                    &theme_copy,
                    MacScrollbarAxis::Vertical,
                    true,
                    corner_inset,
                    v_top_inset,
                ));
            }
            if axes.has_horizontal() {
                patch.child(build_scrollbar_track(
                    h_key.clone(),
                    target,
                    tracker,
                    &theme_copy,
                    MacScrollbarAxis::Horizontal,
                    true,
                    corner_inset,
                    0.0,
                ));
            }
        });
    }
    host
}
