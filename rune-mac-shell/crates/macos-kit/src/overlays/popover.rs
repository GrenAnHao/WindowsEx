//! macOS 27 `MacPopover` (`GlassTier::Popover`, `r = 20pt`, `20pt` padding, `8pt` gap,
//! unified native GPU `BOOLEAN_OPERATION(UNION)` 12-direction Cartouche SDF via
//! `apply_liquid_glass_with_spec` + `macos_optical::CartoucheSpec`, arrow-tip anchored spring reveal,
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

use macos_optical::CartoucheSpec;
use rune::{Align, Anim, El, Side, Spring, TextStyle, Transition, Vec2, col, row, text};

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
            compact_tooltip: false,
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
mod tests;
