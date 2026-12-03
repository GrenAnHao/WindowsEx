//! macOS 27 `MacPopover` (`GlassTier::Popover`, `r = 20pt`, `20pt` padding, `8pt` gap,
//! unified native GPU `BOOLEAN_OPERATION(UNION)` 12-direction Cartouche SDF via
//! `apply_liquid_glass_with_spec` + `rune::CartoucheSpec`, arrow-tip anchored spring reveal,
//! WWDC25 `container_leads_content_anim`, and `Alpha == 0` outer shadow headroom).
//!
//! Official Figma node provenance (`207:14483` / `121:11291`, fixing `T3-P2-04`):
//! - 4 edge-centered `46.0 × 10.5 pt` cartouches:
//!   - `Top (Center)`: `4336:13292` (`121:11348` / `4336:13289`)
//!   - `Bottom (Center)`: `4336:13280` / `2402:3382` (`121:11324` / `4336:13277`)
//!   - `Leading (Middle)`: `4336:13304` (`121:11372` / `4336:13301`)
//!   - `Trailing (Middle)`: `4336:13268` (`121:11300` / `4336:13265`)
//! - 8 corner-anchored asymmetric `39.01/39.02 × 30.5 pt` cartouches wrapping smoothly into the
//!   `r = 20pt` superellipse corner arc (e.g. `Bottom (Trailing)` `4336:13276` / `121:11316`).

use rune::{Align, Anim, CartoucheSpec, El, Side, Spring, TextStyle, Transition, Vec2, col, row, text};

use crate::materials::{
    apply_density_glass, apply_elevation_shadow, apply_popover_density_glass, shadow_wrapper,
};
use crate::motion::{
    MacMotion, PANEL_POP_INITIAL_SCALE, POPOVER_CONTENT_OPEN_DELAY_SECS, SPRING_PANEL_POP,
    container_leads_content_anim,
};
use crate::overlay_host::panel_overlay_transition;
use crate::theme::MacTheme;
use crate::tokens::{
    FloatingElevation, MacTextRole, MacTypography, OpticalDensityTier, POPOVER_CORNER_RADIUS_DIP,
    POPOVER_GAP_DIP, POPOVER_PADDING_DIP, POPOVER_SHADOW_MARGIN_DIP, WINDOW_SHADOW_MARGIN_DIP,
};

/// Official macOS 27 `Popover` arrow-tip spring reveal initial scale (`interactions.md` §2.4: `0.88`).
pub const POPOVER_REVEAL_INITIAL_SCALE: f32 = 0.88;

/// Unified 12-way Popover arrow width at the neck (`22.0pt`).
pub const POPOVER_ARROW_WIDTH_DIP: f32 = 22.0;

/// Unified 12-way Popover arrow protrusion height from the body edge (`11.0pt`).
pub const POPOVER_ARROW_HEIGHT_DIP: f32 = 11.0;

/// Unified 12-way Popover rounded apex radius (`2.5pt`).
pub const POPOVER_ARROW_TIP_RADIUS_DIP: f32 = 2.5;

/// Unified 12-way Popover bounded quadratic `smin_quad` neck fillet radius (`5.0pt`).
pub const POPOVER_ARROW_NECK_FILLET_DIP: f32 = 5.0;

/// Minimum safe distance from either outer corner to the arrow center along a `r = 20pt`
/// superellipse edge (`tangent_reach = 20 * 1.25 = 25pt` + `arrow_w/2 = 11pt` + `neck_k = 5pt` +
/// `2pt` clearance = `43.0pt`), guaranteeing zero corner-arc collision or hanging wings.
pub const POPOVER_ARROW_MIN_EDGE_INSET_DIP: f32 =
    POPOVER_CORNER_RADIUS_DIP * 1.25 + POPOVER_ARROW_WIDTH_DIP * 0.5 + POPOVER_ARROW_NECK_FILLET_DIP + 2.0;

/// Minimum body height (`>= 2 * min_edge_inset = 88.0pt`) enforced for `Leading` / `Trailing`
/// side-arrow popovers so side arrows NEVER intrude into the top/bottom `r = 20pt` superellipse corners.
pub const POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP: f32 = POPOVER_ARROW_MIN_EDGE_INSET_DIP * 2.0 + 2.0;

/// Retained public alias for [`POPOVER_ARROW_MIN_EDGE_INSET_DIP`] (`43.0pt`).
pub const POPOVER_CORNER_CARTOUCHE_TIP_INSET_DIP: f32 = POPOVER_ARROW_MIN_EDGE_INSET_DIP;

/// Default Popover body extent (`200.0pt`) used to compute corner cartouche offset when width/height is auto.
const POPOVER_DEFAULT_EXTENT_DIP: f32 = 200.0;

/// Edge of [`MacPopover`] facing its trigger anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PopoverEdge {
    /// Popover appears below its trigger; top edge faces the trigger.
    #[default]
    Top,
    /// Popover appears above its trigger; bottom edge faces the trigger.
    Bottom,
    /// Popover appears to the trailing side of its trigger; leading edge faces the trigger.
    Leading,
    /// Popover appears to the leading side of its trigger; trailing edge faces the trigger.
    Trailing,
}

/// Alignment of the Popover `UNION` cartouche along its [`PopoverEdge`], combining with the
/// 4 edges to span all **12 official Figma directions** (`4` centered `46×10.5pt` + `8`
/// corner-anchored `39.01/39.02×30.5pt`, `121:11291`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PopoverArrowAlignment {
    /// Centered / Middle (`46.0 × 10.5 pt`, `corner_anchored = false`).
    #[default]
    Center,
    /// Leading (on Top/Bottom edges) or Top (on Leading/Trailing edges) corner-anchored variant
    /// (`39.01 × 30.5 pt`, `corner_anchored = true`).
    Start,
    /// Trailing (on Top/Bottom edges) or Bottom (on Leading/Trailing edges) corner-anchored variant
    /// (`39.02 × 30.5 pt`, `corner_anchored = true`).
    End,
}

impl PopoverArrowAlignment {
    /// All 3 alignments along an edge.
    pub const ALL: [Self; 3] = [Self::Start, Self::Center, Self::End];

    /// Whether this alignment selects one of the 8 asymmetric corner-anchored cartouche variants.
    #[inline]
    pub const fn is_corner_anchored(self) -> bool {
        !matches!(self, Self::Center)
    }
}

impl PopoverEdge {
    /// All 4 edges.
    pub const ALL: [Self; 4] = [Self::Top, Self::Bottom, Self::Leading, Self::Trailing];

    /// All 12 official macOS 27 Popover `(edge, alignment)` placements (`4` centered + `8` corner).
    pub const ALL_12_PLACEMENTS: [(Self, PopoverArrowAlignment); 12] = [
        (Self::Top, PopoverArrowAlignment::Start),
        (Self::Top, PopoverArrowAlignment::Center),
        (Self::Top, PopoverArrowAlignment::End),
        (Self::Bottom, PopoverArrowAlignment::Start),
        (Self::Bottom, PopoverArrowAlignment::Center),
        (Self::Bottom, PopoverArrowAlignment::End),
        (Self::Leading, PopoverArrowAlignment::Start),
        (Self::Leading, PopoverArrowAlignment::Center),
        (Self::Leading, PopoverArrowAlignment::End),
        (Self::Trailing, PopoverArrowAlignment::Start),
        (Self::Trailing, PopoverArrowAlignment::Center),
        (Self::Trailing, PopoverArrowAlignment::End),
    ];

    /// Edge discriminator matching `rune::CartoucheSpec::edge` (`0=Top, 1=Bottom, 2=Leading, 3=Trailing`).
    #[inline]
    pub const fn cartouche_edge_index(self) -> u8 {
        match self {
            Self::Top => 0,
            Self::Bottom => 1,
            Self::Leading => 2,
            Self::Trailing => 3,
        }
    }

    /// Computes the exact native GPU [`CartoucheSpec`] for any of the 12 official Popover
    /// directions (`liquid_glass.wgsl` unified single-pass `sd_popover_12way` SDF with safe
    /// superellipse edge inset `min_edge_inset = 25 + 11 + 5 + 2 = 43.0pt`).
    #[inline]
    pub fn cartouche_spec(
        self,
        alignment: PopoverArrowAlignment,
        body_w: f32,
        body_h: f32,
        custom_offset: Option<f32>,
    ) -> CartoucheSpec {
        let edge_len = match self {
            Self::Top | Self::Bottom => body_w.max(40.0),
            Self::Leading | Self::Trailing => body_h.max(40.0),
        };
        let half_len = edge_len * 0.5;
        let safe_inset = POPOVER_ARROW_MIN_EDGE_INSET_DIP.min(half_len);
        let max_off = (half_len - safe_inset).max(0.0);
        let (offset, dynamic_end_snap) = match custom_offset {
            Some(off) if off.is_finite() => (off.clamp(-max_off, max_off), false),
            _ => match alignment {
                PopoverArrowAlignment::Center => (0.0, false),
                PopoverArrowAlignment::Start => (-max_off, true),
                PopoverArrowAlignment::End => (max_off, true),
            },
        };
        CartoucheSpec {
            edge: self.cartouche_edge_index(),
            offset,
            corner_anchored: dynamic_end_snap,
        }
    }

    /// Normalized scale/reveal pivot `[x, y]` centered on the trigger edge.
    #[inline]
    pub const fn origin_unit(self) -> [f32; 2] {
        self.arrow_tip_origin_unit(PopoverArrowAlignment::Center)
    }

    /// Normalized scale/reveal pivot `[x, y]` anchored right at the Cartouche arrow tip
    /// (`interactions.md` §2.4) for any of the 12 `(edge, alignment)` combinations.
    #[inline]
    pub const fn arrow_tip_origin_unit(self, alignment: PopoverArrowAlignment) -> [f32; 2] {
        let along = match alignment {
            PopoverArrowAlignment::Start => 0.15,
            PopoverArrowAlignment::Center => 0.5,
            PopoverArrowAlignment::End => 0.85,
        };
        match self {
            Self::Top => [along, 0.0],
            Self::Bottom => [along, 1.0],
            Self::Leading => [0.0, along],
            Self::Trailing => [1.0, along],
        }
    }

    /// Corresponding Rune [`Side`] relative to the trigger anchor when mounted with `El::anchored`.
    #[inline]
    pub const fn anchor_side(self) -> Side {
        match self {
            Self::Top => Side::Bottom,
            Self::Bottom => Side::Top,
            Self::Leading => Side::Right,
            Self::Trailing => Side::Left,
        }
    }

    /// Directional travel nudge `(dx, dy)` in DIPs away from the trigger on entrance.
    #[inline]
    pub const fn entrance_nudge_dip(self) -> (f32, f32) {
        match self {
            Self::Top => (0.0, -4.0),
            Self::Bottom => (0.0, 4.0),
            Self::Leading => (-4.0, 0.0),
            Self::Trailing => (4.0, 0.0),
        }
    }
}

/// Resolved WWDC25 **Container-Leads-Content** transition metadata for [`MacPopover`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopoverMotionMetrics {
    pub origin: [f32; 2],
    pub initial_scale: f32,
    pub container_spring: Spring,
    pub container_opacity_spring: Spring,
    pub content_anim: Anim,
    pub reduce_motion: bool,
}

impl PopoverMotionMetrics {
    /// Resolves the standard edge-centered popover entrance curves for `edge` and `reduce_motion`.
    ///
    /// When `reduce_motion` is `true`:
    /// - spatial scale collapses to `1.0` (`container_spring == Spring::NONE`),
    /// - container opacity resolves to a `<= 80ms` pure crossfade,
    /// - inner content delay collapses to `Anim::INSTANT` (`delay == 0.0`).
    pub fn resolve(edge: PopoverEdge, reduce_motion: bool) -> Self {
        Self {
            origin: edge.origin_unit(),
            initial_scale: if reduce_motion {
                1.0
            } else {
                PANEL_POP_INITIAL_SCALE
            },
            container_spring: MacMotion::resolve(SPRING_PANEL_POP, reduce_motion),
            container_opacity_spring: MacMotion::resolve_opacity(SPRING_PANEL_POP, reduce_motion),
            content_anim: container_leads_content_anim(
                POPOVER_CONTENT_OPEN_DELAY_SECS,
                reduce_motion,
            ),
            reduce_motion,
        }
    }

    /// Resolves arrow-tip anchored reveal curves (`interactions.md` §2.4: `scale = 0.88 -> 1.0`
    /// pivoted at the Cartouche tip, collapsing to `1.0` + `<= 80ms` fade under `reduce_motion`).
    pub fn resolve_with_alignment(
        edge: PopoverEdge,
        alignment: PopoverArrowAlignment,
        show_arrow: bool,
        reduce_motion: bool,
    ) -> Self {
        let initial_scale = if reduce_motion {
            1.0
        } else if show_arrow {
            POPOVER_REVEAL_INITIAL_SCALE
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        Self {
            origin: edge.arrow_tip_origin_unit(alignment),
            initial_scale,
            container_spring: MacMotion::resolve(SPRING_PANEL_POP, reduce_motion),
            container_opacity_spring: MacMotion::resolve_opacity(SPRING_PANEL_POP, reduce_motion),
            content_anim: container_leads_content_anim(
                POPOVER_CONTENT_OPEN_DELAY_SECS,
                reduce_motion,
            ),
            reduce_motion,
        }
    }
}

/// macOS 27.0.2 anchored frosted-glass popover (`GlassTier::Popover`, `r = 20pt`,
/// `20pt` padding, `8pt` gap, unified GPU `Cartouche UNION` SDF across all 12 directions,
/// arrow-tip spring reveal, WWDC25 container-leads-content fade, and `Alpha == 0` shadow wrapper).
pub struct MacPopover {
    key: Option<String>,
    title: Option<String>,
    edge: PopoverEdge,
    arrow_alignment: PopoverArrowAlignment,
    arrow_offset: Option<f32>,
    show_arrow: bool,
    transient: bool,
    on_dismiss: Option<Box<dyn FnOnce(El) -> El>>,
    width: Option<f32>,
    height: Option<f32>,
    padding: f32,
    gap: f32,
    elevation: Option<FloatingElevation>,
    shadow_margin: f32,
    anchor: Option<(String, Align, f32)>,
    children: Vec<El>,
}

impl Default for MacPopover {
    fn default() -> Self {
        Self::new()
    }
}

impl MacPopover {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            edge: PopoverEdge::Top,
            arrow_alignment: PopoverArrowAlignment::Center,
            arrow_offset: None,
            show_arrow: false,
            transient: true,
            on_dismiss: None,
            width: None,
            height: None,
            padding: POPOVER_PADDING_DIP,
            gap: POPOVER_GAP_DIP,
            elevation: None,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            anchor: None,
            children: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn edge(mut self, edge: PopoverEdge) -> Self {
        self.edge = edge;
        self
    }

    /// Selects centered (`46×10.5pt`) vs corner-anchored (`Start` / `End`, `39.01/39.02×30.5pt`)
    /// `UNION` cartouche placement along `edge`.
    pub fn arrow_alignment(mut self, alignment: PopoverArrowAlignment) -> Self {
        self.arrow_alignment = alignment;
        self
    }

    /// Sets an explicit cartouche offset along `edge` from center in DIPs.
    pub fn arrow_offset(mut self, offset_dip: f32) -> Self {
        self.arrow_offset = offset_dip.is_finite().then_some(offset_dip);
        self
    }

    /// Shows Apple's official macOS 27 unified GPU `Cartouche UNION` beak (`10.5pt` protrusion,
    /// unified glass refraction, rim, and zero base seam) on `edge`.
    pub fn show_arrow(mut self, show: bool) -> Self {
        self.show_arrow = show;
        self
    }

    /// Enables or disables transient outside-click & `Escape` auto-dismiss (`interactions.md` §2.4).
    pub fn transient(mut self, transient: bool) -> Self {
        self.transient = transient;
        self
    }

    /// Registers a transient dismiss callback invoked on outside-click or `Escape`.
    pub fn on_dismiss<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_dismiss = Some(Box::new(move |e: El| e.modal(true, f)));
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 0.0 {
            self.width = Some(width);
        }
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 {
            self.height = Some(height);
        }
        self
    }

    pub fn size(self, width: f32, height: f32) -> Self {
        self.width(width).height(height)
    }

    pub fn padding(mut self, padding: f32) -> Self {
        if padding.is_finite() && padding >= 0.0 {
            self.padding = padding;
        }
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        if gap.is_finite() && gap >= 0.0 {
            self.gap = gap;
        }
        self
    }

    pub fn elevation(mut self, elevation: FloatingElevation) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Sets outer shadow headroom (`WINDOW_SHADOW_MARGIN_DIP = 72.0` default for `r = 48`
    /// `MenuPopover`; compact margins `< 60 DIP` auto-calibrate to `FloatingElevation::Popover`
    /// unless `.elevation(...)` is explicitly specified; `0.0` omits wrapper).
    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    /// Anchors this popover relative to a keyed trigger element in the same Rune tree.
    pub fn anchor(mut self, trigger_key: impl Into<String>, align: Align, gap: f32) -> Self {
        self.anchor = Some((trigger_key.into(), align, gap.max(0.0)));
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.children.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(children);
        self
    }

    /// Resolves the GPU [`CartoucheSpec`] when `show_arrow` is enabled, or `None` otherwise.
    #[inline]
    pub fn resolved_cartouche(&self) -> Option<CartoucheSpec> {
        if !self.show_arrow {
            return None;
        }
        let bw = self.width.unwrap_or(POPOVER_DEFAULT_EXTENT_DIP);
        let bh = self.height.unwrap_or(POPOVER_DEFAULT_EXTENT_DIP);
        Some(self.edge.cartouche_spec(
            self.arrow_alignment,
            bw,
            bh,
            self.arrow_offset,
        ))
    }

    /// Builds the declarative Rune `El` tree for this popover.
    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let cartouche = self.resolved_cartouche();
        let motion = PopoverMotionMetrics::resolve_with_alignment(
            self.edge,
            self.arrow_alignment,
            self.show_arrow,
            theme.reduce_motion,
        );

        // Inner content mounts synchronously at 100% with the pre-composited glass shell so no
        // transparent or delayed-content ghost frames ever occur on Frame 0.
        let mut content = col()
            .key("mac-popover-content")
            .w_full()
            .padding(self.padding)
            .gap(self.gap)
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(POPOVER_CORNER_RADIUS_DIP);
        if self.height.is_some() {
            content = content.h_full();
        }

        if let Some(title) = &self.title {
            let header_style: TextStyle = MacTypography::style(MacTextRole::Headline, false);
            content = content.child(
                row()
                    .w_full()
                    .center_y()
                    .child(text(title.as_str()).font(header_style).color(palette.label_primary)),
            );
        }
        content = content.children(self.children);

        // Keep `.clip_rounded` strictly on inner `content`; clipping `card` itself truncates both
        // the outward `UNION` cartouche beak and outer elevation shadows.
        let mut card = col()
            .role("dialog")
            .radius(POPOVER_CORNER_RADIUS_DIP)
            .origin(motion.origin[0], motion.origin[1])
            .instant_changes();

        if let Some(key) = self.key {
            card = card.key(key);
        }
        if let Some(title) = self.title {
            card = card.label(title);
        }
        if let Some(w) = self.width {
            card = card.w(w);
        }
        let is_side_arrow =
            self.show_arrow && matches!(self.edge, PopoverEdge::Leading | PopoverEdge::Trailing);
        if let Some(h) = self.height {
            let eff_h = if is_side_arrow {
                h.max(POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP)
            } else {
                h
            };
            card = card.h(eff_h);
        } else if is_side_arrow {
            card = card.min_h(POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP);
        }

        let effective_elevation = match self.elevation {
            Some(e) => e,
            None if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 => {
                FloatingElevation::Popover
            }
            None => FloatingElevation::MenuPopover,
        };

        // Tier 2 `FloatingMenuAndPopover`: fixed 28px blur sigma + Dark rgba(30,30,36,0.78) /
        // Light rgba(246,246,249,0.84) at 100% density from Frame 0.
        if let Some(c) = cartouche {
            // Single-pass unified SDF glass + exterior drop shadow (`d_popover` drives alpha,
            // refraction normal, inside contour, top specular, AND drop shadow -> zero throat seam!).
            card = apply_popover_density_glass(
                card,
                POPOVER_CORNER_RADIUS_DIP,
                c,
                effective_elevation,
                theme,
            );
        } else {
            card = apply_density_glass(
                card,
                OpticalDensityTier::FloatingMenuAndPopover,
                POPOVER_CORNER_RADIUS_DIP,
                None,
                theme,
            );
            card = apply_elevation_shadow(card, effective_elevation, theme.dark);
        }

        // Pre-composited Frame-0 entrance: locked 1.0 whole-layer opacity + 110 ms anchor
        // micro-scale (`0.96 -> 1.0`) pivoted at arrow tip (0.0% sharp glyph bleed on Frame 0).
        let (transition, enter_anim, exit_anim) = panel_overlay_transition(
            Vec2::new(motion.origin[0], motion.origin[1]),
            theme.reduce_motion,
        );
        card = card
            .hit()
            .transition(transition)
            .transition_motion(enter_anim, exit_anim)
            .child(content);

        if self.transient
            && let Some(dismiss) = self.on_dismiss
        {
            card = dismiss(card);
        }

        let wrapped = if self.shadow_margin > 0.0 {
            // Ensure arrow-bearing popovers always have >= POPOVER_SHADOW_MARGIN_DIP (36pt)
            // headroom so `shadow_wrapper`'s `clip_fade` never clips or flattens the 11pt arrow tip!
            let effective_margin = if self.show_arrow {
                self.shadow_margin.max(POPOVER_SHADOW_MARGIN_DIP)
            } else {
                self.shadow_margin
            };
            shadow_wrapper(effective_margin, card)
        } else if self.show_arrow {
            // Even without shadow_wrapper, reserve unclipped `arrow_h + 4pt` clearance on the
            // arrow side so parent layout containers never slice the rounded 2.5pt arrow apex.
            // Explicitly opt out of Rune's default `Transition::opacity()` so this padding wrapper
            // never attenuates Frame-0 material opacity!
            let pad = POPOVER_ARROW_HEIGHT_DIP + 4.0;
            let pad_box = rune::el()
                .transition(Transition::none())
                .motion(Spring::NONE);
            match self.edge {
                PopoverEdge::Top => pad_box.pt(pad).child(card),
                PopoverEdge::Bottom => pad_box.pb(pad).child(card),
                PopoverEdge::Leading => pad_box.pl(pad).child(card),
                PopoverEdge::Trailing => pad_box.pr(pad).child(card),
            }
        } else {
            card
        };

        if let Some((trigger_key, align, gap)) = self.anchor {
            wrapped.anchored_fit(trigger_key, self.edge.anchor_side(), align, gap)
        } else {
            wrapped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::REDUCE_MOTION_MAX_FADE_MS;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn popover_all_12_cartouche_directions_and_reduce_motion_match_spec() {
        assert_eq!(PopoverEdge::ALL_12_PLACEMENTS.len(), 12);
        assert_eq!(PopoverEdge::Top.origin_unit(), [0.5, 0.0]);
        assert_eq!(PopoverEdge::Bottom.origin_unit(), [0.5, 1.0]);
        assert_eq!(PopoverEdge::Leading.origin_unit(), [0.0, 0.5]);
        assert_eq!(PopoverEdge::Trailing.origin_unit(), [1.0, 0.5]);

        // Centered 46×10.5 variants (`corner_anchored = false`, `offset = 0.0`).
        for edge in PopoverEdge::ALL {
            let c = edge.cartouche_spec(PopoverArrowAlignment::Center, 200.0, 200.0, None);
            assert_eq!(c.edge, edge.cartouche_edge_index());
            assert_eq!(c.offset, 0.0);
            assert!(!c.corner_anchored);
        }

        // Safe-inset Start/End variants (`min_edge_inset = 25 + 11 + 5 + 2 = 43.0pt`;
        // `200×200` -> `offset = ±(100 - 43) = ±57.0`, `corner_anchored = true`).
        let bt = PopoverEdge::Bottom.cartouche_spec(PopoverArrowAlignment::End, 200.0, 200.0, None);
        assert_eq!(bt.edge, 1);
        assert!(bt.corner_anchored);
        assert!((bt.offset - 57.0).abs() < 1e-4);

        let tl = PopoverEdge::Top.cartouche_spec(PopoverArrowAlignment::Start, 200.0, 200.0, None);
        assert_eq!(tl.edge, 0);
        assert!(tl.corner_anchored);
        assert!((tl.offset + 57.0).abs() < 1e-4);

        // Short edge (`80pt <= 2 * 43pt`) gracefully clamps `safe_inset = edge_len * 0.5` -> `offset = 0.0`.
        let compact = PopoverEdge::Leading.cartouche_spec(PopoverArrowAlignment::Start, 200.0, 80.0, None);
        assert_eq!(compact.offset, 0.0);

        // Arrow-tip anchored reveal uses `0.88` scale (`interactions.md` §2.4).
        let aligned = PopoverMotionMetrics::resolve_with_alignment(
            PopoverEdge::Top,
            PopoverArrowAlignment::Start,
            true,
            false,
        );
        assert_eq!(aligned.origin, [0.15, 0.0]);
        assert_eq!(aligned.initial_scale, POPOVER_REVEAL_INITIAL_SCALE);

        // Backward-compatible `resolve` keeps WWDC25 constants.
        let normal = PopoverMotionMetrics::resolve(PopoverEdge::Bottom, false);
        assert_eq!(normal.initial_scale, PANEL_POP_INITIAL_SCALE);
        assert_eq!(normal.container_spring, SPRING_PANEL_POP);
        assert!((normal.content_anim.delay - POPOVER_CONTENT_OPEN_DELAY_SECS).abs() < 1e-6);

        let reduced = PopoverMotionMetrics::resolve(PopoverEdge::Bottom, true);
        assert_eq!(reduced.initial_scale, 1.0);
        assert_eq!(reduced.container_spring, Spring::NONE);
        assert!(
            reduced.container_opacity_spring.duration * 1000.0
                <= REDUCE_MOTION_MAX_FADE_MS as f32 + 1e-3
        );
        assert_eq!(reduced.content_anim, Anim::INSTANT);
    }

    #[test]
    fn popover_builds_with_20pt_radius_union_cartouche_and_shadow_wrapper() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::light();
            MacPopover::new()
                .key("inspector-popover")
                .title("Inspector")
                .width(260.0)
                .edge(PopoverEdge::Leading)
                .arrow_alignment(PopoverArrowAlignment::Start)
                .show_arrow(true)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .child(text("Popover details"))
                .build(&theme)
        }

        let mut rt = Runtime::new((), view, (420.0, 320.0), Env::new(false, 1.5));
        rt.frame(0.0);
        let (card_rect, _) = rt.presented("inspector-popover").expect("popover card");
        let (content_rect, _) = rt.presented("mac-popover-content").expect("popover content");
        assert!((card_rect[2] - 260.0).abs() < 1.0);
        assert!((card_rect[0] - POPOVER_SHADOW_MARGIN_DIP).abs() < 1.0);
        assert!((card_rect[1] - POPOVER_SHADOW_MARGIN_DIP).abs() < 1.0);
        assert_eq!(content_rect[0], card_rect[0]);
        // Confirm detached legacy flat SVG caret element is completely gone.
        assert!(rt.presented("mac-popover-caret").is_none());
    }

    #[test]
    fn popover_opens_at_precomposited_frame0_opacity_without_wireframe_ghost() {
        use crate::overlay_host::OVERLAY_PANEL_ENTER_ALPHA;

        fn view(open: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            let mut root = rune::el().w_full().h_full().child(
                rune::el()
                    .key("open-pop-btn")
                    .size(80.0, 28.0)
                    .on_press(|o: &mut bool| *o = true),
            );
            if *open {
                root = root.child(
                    MacPopover::new()
                        .key("live-pop-card")
                        .title("Display & Appearance")
                        .edge(PopoverEdge::Top)
                        .arrow_alignment(PopoverArrowAlignment::Center)
                        .show_arrow(true)
                        .no_shadow_margin()
                        .width(260.0)
                        .child(text("Popover body"))
                        .build(&theme),
                );
            }
            root
        }

        let mut rt = Runtime::new(false, view, (420.0, 320.0), Env::new(true, 1.5));
        rt.frame(0.0);
        rt.pointer_down(24.0, 14.0);
        rt.pointer_up(24.0, 14.0);
        rt.frame(1.0 / 60.0);
        let (_, card_op) = rt
            .presented("live-pop-card")
            .expect("popover mounted on Frame 0");
        let (_, content_op) = rt
            .presented("mac-popover-content")
            .expect("popover content mounted on Frame 0");
        assert!(
            card_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
            "MacPopover must open at locked 1.0 opacity on Frame 0, got {card_op}"
        );
        assert!(
            (content_op - card_op).abs() < 1e-3,
            "MacPopover inner content must track whole-layer opacity without child fade lag on Frame 0 (card={card_op}, content={content_op})"
        );
        // Settle the 110ms entrance and verify full 1.0 opacity.
        rt.frame(0.25);
        let (_, settled_card_op) = rt.presented("live-pop-card").expect("popover settled");
        let (_, settled_content_op) = rt
            .presented("mac-popover-content")
            .expect("popover content settled");
        assert!(settled_card_op >= 0.999 && settled_content_op >= 0.999);
    }

    #[test]
    fn floating_overlays_emit_unclipped_soft_shadows_in_offscreen_render() {
        use crate::icons::MacIcon;
        use crate::overlays::{
            AlertAction, MacAlert, MacMenu, MacMenuItem, MacMiniHud, MacNotificationBanner,
            MacSaveDialog, MacSheet, NotificationPresentation, SaveDialogSize,
        };
        use rune::el;
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

        let gpu = Gpu::test_headless().expect("headless GPU");
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scale = 1.5_f32;
        let margin = POPOVER_SHADOW_MARGIN_DIP;

        fn measure(
            theme: &MacTheme,
            scale: f32,
            build: fn(&MacTheme, &mut Cx<MacTheme>) -> El,
        ) -> (f32, f32) {
            let mut rt = Runtime::new(*theme, build, (1280.0, 960.0), Env::new(theme.dark, scale));
            rt.set_transparent(true);
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            let r = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("ov-probe-box"))
                .expect("ov-probe-box")
                .rect;
            (r[2].ceil(), r[3].ceil())
        }

        fn render_probe(
            gpu: &Gpu,
            renderer: &mut Renderer,
            theme: &MacTheme,
            scale: f32,
            sz: (f32, f32),
            build: fn(&MacTheme, &mut Cx<MacTheme>) -> El,
        ) -> (u32, u32, Vec<u8>) {
            let mut rt = Runtime::new(*theme, build, sz, Env::new(theme.dark, scale));
            rt.set_transparent(true);
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            let pw = (sz.0 * scale).round() as u32;
            let ph = (sz.1 * scale).round() as u32;
            let target = Offscreen::new(&gpu.device, pw, ph);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        }

        fn v_popover(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacPopover::new()
                        .size(220.0, 140.0)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .title("Probe Popover")
                        .build(th),
                ),
            )
        }
        fn v_menu(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacMenu::new()
                        .width(210.0)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .item(MacMenuItem::new("a", "Open").shortcut("⌘O"))
                        .item(MacMenuItem::new("b", "Save").shortcut("⌘S"))
                        .build(th),
                ),
            )
        }
        fn v_alert(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacAlert::new("Probe Alert", "Shadow check.")
                        .overlay(false)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .action(AlertAction::cancel("Cancel"))
                        .action(AlertAction::primary("OK"))
                        .build(th),
                ),
            )
        }
        fn v_sheet(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacSheet::new()
                        .title("Probe Sheet")
                        .width(260.0)
                        .height(140.0)
                        .overlay(false)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .build(th),
                ),
            )
        }
        fn v_save(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacSaveDialog::new(SaveDialogSize::Small)
                        .overlay(false)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .build(th),
                ),
            )
        }
        fn v_notif(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacNotificationBanner::new("Notice", "Shadow check.")
                        .app_icon(&MacIcon::BELL, crate::tokens::MacAccent::Blue)
                        .presentation(NotificationPresentation::Single)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .build(th),
                ),
            )
        }
        fn v_hud(th: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            col().w_full().h_full().items_start().child(
                el().key("ov-probe-box").child(
                    MacMiniHud::volume(68, false)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .build(th),
                ),
            )
        }

        let mut failures = Vec::new();
        for theme in [
            MacTheme::dark().with_dpi_scale(scale),
            MacTheme::light().with_dpi_scale(scale),
        ] {
            for (name, view, is_panel) in [
                ("MacPopover", v_popover as fn(&MacTheme, &mut Cx<MacTheme>) -> El, false),
                ("MacMenu", v_menu, false),
                ("MacAlert", v_alert, true),
                ("MacSheet", v_sheet, true),
                ("MacSaveDialog", v_save, true),
                ("MacNotification", v_notif, false),
                ("MacMiniHud", v_hud, false),
            ] {
                let sz = measure(&theme, scale, view);
                let card_w = sz.0 - margin * 2.0;
                let card_h = sz.1 - margin * 2.0;
                let (pw, ph, px) = render_probe(&gpu, &mut renderer, &theme, scale, sz, view);
                let sample = |x_dip: f32, y_dip: f32| -> u8 {
                    let x = (x_dip * scale).round().clamp(0.0, (pw - 1) as f32) as usize;
                    let y = (y_dip * scale).round().clamp(0.0, (ph - 1) as f32) as usize;
                    px[(y * pw as usize + x) * 4 + 3]
                };
                let mid_x = margin + card_w * 0.5;
                let mid_y = margin + card_h * 0.5;
                let l2 = sample(margin - 2.0, mid_y);
                let l10 = sample(margin - 10.0, mid_y);
                let l22 = sample(margin - 22.0, mid_y);
                let r2 = sample(margin + card_w + 2.0, mid_y);
                let r10 = sample(margin + card_w + 10.0, mid_y);
                let r22 = sample(margin + card_w + 22.0, mid_y);
                let t6 = sample(mid_x, margin - 6.0);
                let t8 = sample(mid_x, margin - 8.0);
                let t18 = sample(mid_x, margin - 18.0);
                let b2 = sample(mid_x, margin + card_h + 2.0);
                let b6 = sample(mid_x, margin + card_h + 6.0);
                let b12 = sample(mid_x, margin + card_h + 12.0);
                let b24 = sample(mid_x, margin + card_h + 24.0);
                let mut border_bad = false;
                for x in 0..pw as usize {
                    if px[x * 4 + 3] != 0 || px[((ph as usize - 1) * pw as usize + x) * 4 + 3] != 0 {
                        border_bad = true;
                        break;
                    }
                }
                for y in 0..ph as usize {
                    if px[(y * pw as usize) * 4 + 3] != 0 || px[(y * pw as usize + pw as usize - 1) * 4 + 3] != 0 {
                        border_bad = true;
                        break;
                    }
                }
                if border_bad {
                    failures.push(format!("{name} dark={}: perimeter alpha != 0", theme.dark));
                }
                if is_panel {
                    let l12 = sample(margin - 12.0, mid_y);
                    let l28 = sample(margin - 28.0, mid_y);
                    let b14 = sample(mid_x, margin + card_h + 14.0);
                    let b30 = sample(mid_x, margin + card_h + 30.0);
                    if !(l2 >= l12 && l12 > l28 && l28 <= 8) {
                        failures.push(format!(
                            "{name} dark={}: panel left decay d2={l2} d12={l12} d28={l28}",
                            theme.dark
                        ));
                    }
                    if !(b2 > b14 && b14 > b30 && b30 <= 8 && b14 >= t6) {
                        failures.push(format!(
                            "{name} dark={}: panel bottom decay b2={b2} b14={b14} b30={b30} t6={t6}",
                            theme.dark
                        ));
                    }
                } else {
                    if !(l2 > l10 && l10 > l22 && l22 <= 10) {
                        failures.push(format!(
                            "{name} dark={}: left decay d2={l2} d10={l10} d22={l22}",
                            theme.dark
                        ));
                    }
                    if !(r2 > r10 && r10 > r22 && r22 <= 10) {
                        failures.push(format!(
                            "{name} dark={}: right decay d2={r2} d10={r10} d22={r22}",
                            theme.dark
                        ));
                    }
                    if !(t8 <= 16 && t18 <= 4) {
                        failures.push(format!(
                            "{name} dark={}: top smear t8={t8} t18={t18}",
                            theme.dark
                        ));
                    }
                    if !(b2 > b12 && b12 > b24 && b6 > t6) {
                        failures.push(format!(
                            "{name} dark={}: bottom b2={b2} b6={b6} b12={b12} b24={b24} t6={t6}",
                            theme.dark
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "Shadow probe failures:\n{}", failures.join("\n"));
    }

    #[test]
    fn batch4_visual_qa_sheets_render_cleanly() {
        use std::fs::File;
        use std::io::BufWriter;
        use std::path::PathBuf;

        use crate::chrome::sidebar::{
            MacSidebar, MacSidebarItem, MacSidebarSection, SidebarRowDensity,
        };
        use crate::chrome::window::{
            MacToolbar, MacToolbarGroup, MacToolbarPopUp, MacToolbarPullDown, MacToolbarSearch,
            MacTrafficLights, MacUtilityPanel, MacUtilityPanelTabBar, MacWindowChrome,
            TrafficLightSize, WindowChromeConfig, mac_toolbar_glass_button, mac_toolbar_separator,
        };
        use crate::controls::button::{ButtonRole, MacArrowButton, MacButton, MacToggleButton};
        use crate::controls::popup::{MacPopUpButton, MacPullDownButton};
        use crate::controls::segmented::MacSegmentedControl;
        use crate::icons::MacIcon;
        use crate::overlays::menu::{MacMenu, MacMenuItem};
        use crate::overlays::tooltip::MacTooltip;
        use crate::theme::{ControlState, SurfaceContext};
        use crate::tokens::sizes::ControlSize;
        use crate::tokens::srgb_hex;
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
        use rune::el;

        let Ok(out_dir_raw) = std::env::var("MACOS_KIT_B4_QA_DIR") else {
            return;
        };
        let out_dir = PathBuf::from(out_dir_raw);
        std::fs::create_dir_all(&out_dir).expect("create MACOS_KIT_B4_QA_DIR");

        let gpu = Gpu::test_headless().expect("headless GPU");
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scale = 1.5_f32;

        let mut render_sheet =
            |name: &str, w: f32, h: f32, dark: bool, build: fn(&(), &mut Cx<()>) -> El| {
                let mut rt = Runtime::new((), build, (w, h), Env::new(dark, scale));
                rt.frame(0.0);
                rt.frame(1.0 / 60.0);
                let pw = (w * scale).round() as u32;
                let ph = (h * scale).round() as u32;
                let target = Offscreen::new(&gpu.device, pw, ph);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
                let rgba = target.read(&gpu.device);
                assert!(rgba.iter().any(|&b| b != 0), "{name}: empty render");

                let path = out_dir.join(name);
                let file = File::create(&path).expect("create sheet png");
                let mut enc = png::Encoder::new(BufWriter::new(file), pw, ph);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut writer = enc.write_header().expect("png header");
                writer.write_image_data(&rgba).expect("png data");
            };

        fn build_controls_overlays_column(theme: &MacTheme) -> El {
            let over_glass_theme = MacTheme {
                context: SurfaceContext::OverGlass,
                ..*theme
            };
            let bg = if theme.dark {
                srgb_hex(0x16171C, 1.0)
            } else {
                srgb_hex(0xF8F7F4, 1.0)
            };
            let stripe_hexes: [u32; 5] = if theme.dark {
                [0x1D3557, 0x3B2F63, 0x1E4D4B, 0x4A2545, 0x263859]
            } else {
                [0x93C5FD, 0xC4B5FD, 0x99F6E4, 0xFBCFE8, 0xFDE68A]
            };
            let mut stripes = row().w_full().h_full();
            for hex in stripe_hexes {
                stripes = stripes.child(el().grow(1.0).h_full().fill(srgb_hex(hex, 1.0)));
            }

            let btn_row = row()
                .gap(10.0)
                .center_y()
                .child(MacButton::new("Default").build(theme))
                .child(
                    MacButton::new("Prominent")
                        .role(ButtonRole::Prominent)
                        .build(theme),
                )
                .child(
                    MacButton::new("Destructive")
                        .role(ButtonRole::Destructive)
                        .build(theme),
                )
                .child(
                    MacButton::new("Borderless")
                        .role(ButtonRole::Borderless)
                        .state(ControlState::Hover)
                        .build(theme),
                )
                .child(
                    MacButton::new("Disabled")
                        .role(ButtonRole::Borderless)
                        .state(ControlState::Disabled)
                        .build(theme),
                )
                .child(
                    MacButton::new("Glass")
                        .role(ButtonRole::Glass)
                        .build(theme),
                )
                .child(MacToggleButton::new("Toggle", true).build(theme))
                .child(MacArrowButton::up_down().build(theme));

            let seg_row = row()
                .gap(12.0)
                .center_y()
                .child(MacSegmentedControl::new(&["Day", "Week", "Month"], Some(1)).build(theme))
                .child(
                    MacSegmentedControl::new(&["One", "Two", "Three"], Some(0))
                        .window_active(false)
                        .build(theme),
                )
                .child(
                    MacSegmentedControl::new(&["Glass A", "Glass B", "Glass C"], Some(1))
                        .build(&over_glass_theme),
                );

            let popup_row = row()
                .gap(12.0)
                .center_y()
                .child(
                    MacPopUpButton::new("qa-pop-1", &["Item One", "Item Two", "Item Three"], Some(0))
                        .size(ControlSize::Medium)
                        .build(theme),
                )
                .child(
                    MacPopUpButton::chevron_only("qa-pop-2", &["Compact A", "Compact B"], Some(0))
                        .size(ControlSize::Medium)
                        .build(theme),
                )
                .child(
                    MacPullDownButton::new(
                        "qa-pd-1",
                        "Actions",
                        &["New", "Duplicate", "Delete"],
                    )
                    .size(ControlSize::Medium)
                    .build(theme),
                )
                .child(MacTooltip::new("Sharp 0px Ultrathick Tooltip").build(theme));

            let menu_el = MacMenu::new()
                .width(210.0)
                .shadow_margin(24.0)
                .header("SECTION HEADER")
                .item(
                    MacMenuItem::new("m-check", "Checked + Icon")
                        .checked(true)
                        .icon(&MacIcon::STAR)
                        .shortcut("⌘⇧S"),
                )
                .item(
                    MacMenuItem::new("m-key", "Hover + Key Active")
                        .icon(&MacIcon::SPARKLES)
                        .shortcut("⌘K")
                        .key_selected(true),
                )
                .separator()
                .item(
                    MacMenuItem::new("m-sub", "Submenu Item")
                        .icon(&MacIcon::FOLDER)
                        .submenu(true),
                )
                .build(theme);

            let pop_center = MacPopover::new()
                .title("Bottom Center")
                .width(190.0)
                .edge(PopoverEdge::Bottom)
                .arrow_alignment(PopoverArrowAlignment::Center)
                .show_arrow(true)
                .shadow_margin(24.0)
                .child(text("Unified 46×10.5 UNION").color(theme.palette().label_secondary))
                .build(theme);

            let pop_corner = MacPopover::new()
                .title("Corner Trailing")
                .width(190.0)
                .edge(PopoverEdge::Bottom)
                .arrow_alignment(PopoverArrowAlignment::End)
                .show_arrow(true)
                .shadow_margin(24.0)
                .child(text("39.02×30.5 corner arc").color(theme.palette().label_secondary))
                .build(theme);

            let overlays_stage = el()
                .w_full()
                .h(340.0)
                .radius(18.0)
                .clip_rounded(18.0)
                .child(stripes.absolute(0.0, 0.0))
                .child(
                    row()
                        .w_full()
                        .h_full()
                        .padding(12.0)
                        .gap(4.0)
                        .center_y()
                        .child(menu_el)
                        .child(pop_center)
                        .child(pop_corner),
                );

            col()
                .w(820.0)
                .h_full()
                .padding(20.0)
                .gap(16.0)
                .fill(bg)
                .child(btn_row)
                .child(seg_row)
                .child(popup_row)
                .child(overlays_stage)
        }

        fn build_controls_overlays_sheet(_: &(), _: &mut Cx<()>) -> El {
            row()
                .w(1640.0)
                .h(560.0)
                .child(build_controls_overlays_column(&MacTheme::light()))
                .child(build_controls_overlays_column(&MacTheme::dark()))
        }

        fn build_chrome_sidebar_band(theme: &MacTheme) -> El {
            let bg = if theme.dark {
                srgb_hex(0x16171C, 1.0)
            } else {
                srgb_hex(0xF8F7F4, 1.0)
            };

            let tl_row = row()
                .gap(14.0)
                .center_y()
                .child(MacTrafficLights::new().build(theme))
                .child(
                    MacTrafficLights::new()
                        .state(ControlState::Hover)
                        .build(theme),
                )
                .child(
                    MacTrafficLights::new()
                        .state(ControlState::Hover)
                        .option_alt_held(true)
                        .build(theme),
                )
                .child(
                    MacTrafficLights::new()
                        .window_active(false)
                        .build(theme),
                )
                .child(
                    MacTrafficLights::new()
                        .size(TrafficLightSize::Utility)
                        .state(ControlState::Hover)
                        .build(theme),
                )
                .child(
                    MacToolbarGroup::new()
                        .compact(true)
                        .item(mac_toolbar_glass_button(
                            "tb-a",
                            &MacIcon::CHEVRON_LEFT,
                            "Back",
                            false,
                            |_: &mut (), _| {},
                            theme,
                        ))
                        .item(mac_toolbar_separator(true, false, theme))
                        .item(mac_toolbar_glass_button(
                            "tb-b",
                            &MacIcon::CHEVRON_RIGHT,
                            "Fwd",
                            false,
                            |_: &mut (), _| {},
                            theme,
                        ))
                        .build(theme),
                )
                .child(MacToolbarPopUp::new("tb-pop", "View").build(theme))
                .child(MacToolbarPullDown::new("tb-pd", &MacIcon::GEAR, "Actions").build(theme))
                .child(MacToolbarSearch::new("tb-search", "").build(theme));

            let sidebar = MacSidebar::new()
                .width(210.0)
                .top_inset(52.0)
                .density(SidebarRowDensity::Medium)
                .section(
                    MacSidebarSection::new("Favorites")
                        .item(
                            MacSidebarItem::new("sb-0", "Recents")
                                .icon(&MacIcon::STAR)
                                .selected(true),
                        )
                        .item(
                            MacSidebarItem::new("sb-1", "Projects")
                                .icon(&MacIcon::FOLDER)
                                .expanded(true),
                        )
                        .item(
                            MacSidebarItem::new("sb-2", "Liquid Glass")
                                .icon(&MacIcon::SPARKLES)
                                .depth(1),
                        ),
                )
                .section(
                    MacSidebarSection::new("Locations")
                        .reveal_chevron(true)
                        .item(MacSidebarItem::new("sb-3", "Shared Drive").icon(&MacIcon::SHARE)),
                )
                .build(theme);

            let main_win = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
                .title("Notes")
                .subtitle("Edited Today")
                .edited(true)
                .document_icon(&MacIcon::DOC)
                .size(720.0, 310.0)
                .sidebar(sidebar)
                .sidebar_toggle(mac_toolbar_glass_button(
                    "sb-toggle",
                    &MacIcon::SIDEBAR_LEFT,
                    "Toggle Sidebar",
                    false,
                    |_: &mut (), _| {},
                    theme,
                ))
                .toolbar(
                    MacToolbar::new()
                        .leading(
                            MacToolbarGroup::new()
                                .item(mac_toolbar_glass_button(
                                    "w-back",
                                    &MacIcon::CHEVRON_LEFT,
                                    "Back",
                                    false,
                                    |_: &mut (), _| {},
                                    theme,
                                ))
                                .build(theme),
                        )
                        .trailing(
                            MacToolbarSearch::new("w-filter", "")
                                .placeholder("Filter")
                                .build(theme),
                        ),
                )
                .content(
                    col()
                        .w_full()
                        .h_full()
                        .padding(18.0)
                        .gap(8.0)
                        .child(
                            text("Active Window + Dual-Blur Sidebar + Hard Top Edge")
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(theme.palette().label_primary),
                        )
                        .child(
                            text("Left-aligned 15pt Bold title, 52pt header & WindowActive r=54 shadow.")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        ),
                )
                .build(theme);

            let util_panel = MacUtilityPanel::new("Inspector")
                .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                .size(280.0, 260.0)
                .tab_bar(MacUtilityPanelTabBar::five_default_tabs(1), theme)
                .content(
                    col()
                        .w_full()
                        .gap(6.0)
                        .child(
                            text("Opaque Window Background")
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(theme.palette().label_primary),
                        )
                        .child(
                            text("18pt header, 13pt Bold title, r=9 Glass pill.")
                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                .color(theme.palette().label_secondary),
                        ),
                )
                .build(theme);

            let inactive_win =
                MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
                    .title("Background Doc")
                    .window_active(false)
                    .size(290.0, 220.0)
                    .content(
                        col()
                            .w_full()
                            .h_full()
                            .padding(16.0)
                            .child(
                                text("Inactive Window (r=21)")
                                    .font(MacTypography::style(MacTextRole::Body, false))
                                    .color(theme.palette().label_secondary),
                            ),
                    )
                    .build(theme);

            col()
                .w(1520.0)
                .h(410.0)
                .padding(16.0)
                .gap(12.0)
                .fill(bg)
                .child(tl_row)
                .child(
                    row()
                        .gap(16.0)
                        .center_y()
                        .child(main_win)
                        .child(util_panel)
                        .child(inactive_win),
                )
        }

        fn build_chrome_sidebar_sheet(_: &(), _: &mut Cx<()>) -> El {
            col()
                .w(1520.0)
                .h(820.0)
                .child(build_chrome_sidebar_band(&MacTheme::light()))
                .child(build_chrome_sidebar_band(&MacTheme::dark()))
        }

        render_sheet(
            "batch4_controls_overlays_light_dark.png",
            1640.0,
            560.0,
            false,
            build_controls_overlays_sheet,
        );
        render_sheet(
            "batch4_chrome_sidebar_light_dark.png",
            1520.0,
            820.0,
            false,
            build_chrome_sidebar_sheet,
        );
    }
}
