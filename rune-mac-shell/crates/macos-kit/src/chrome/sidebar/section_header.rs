use std::f32::consts::FRAC_PI_2;

use rune::{Anim, Curve, Easing, El, TextStyle, Tx, el, icon, row, text};

use crate::icons::MacIcon;
use crate::motion::{MacMotion, SPRING_DISCLOSURE};
use crate::theme::MacTheme;
use crate::tokens::typography::{FONT_WEIGHT_MEDIUM, MacTextStyleExt};

use super::metrics::SidebarRowDensity;

type Apply = Box<dyn FnOnce(El) -> El>;

/// Collapsible section header inside [`MacSidebar`] (`195:8503`, `T1-P1-07`).
///
/// - Dual-state heights: `Small 19/34`, `Medium 22/39`, `Large 25/43` (controlled via
///   [`Self::first_section`], set automatically by [`MacSidebar::build`]).
/// - Typography: `11pt Bold` (Small/Medium) / `13pt Bold` (Large).
/// - Disclosure chevron right-aligned inside a `24pt` trailing slot, hidden by default and
///   revealed on hover via `.hover_group()` + `.group_opacity(0.0, 1.0)`.
pub struct MacSidebarSectionHeader {
    key: Option<String>,
    title: String,
    collapsed: bool,
    first_section: bool,
    density: SidebarRowDensity,
    count: Option<String>,
    trailing: Option<El>,
    reveal_chevron: bool,
    toggle: Option<Apply>,
}

impl MacSidebarSectionHeader {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            key: None,
            title: title.into(),
            collapsed: false,
            first_section: true,
            density: SidebarRowDensity::Medium,
            count: None,
            trailing: None,
            reveal_chevron: false,
            toggle: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }

    /// Marks whether this is the first section (`19/22/25pt`) or a subsequent section (`34/39/43pt`
    /// with `15/17/18pt` top breathing space).
    pub fn first_section(mut self, first: bool) -> Self {
        self.first_section = first;
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count.to_string());
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    /// Forces the disclosure chevron visible at rest (useful for static visual galleries).
    pub fn reveal_chevron(mut self, reveal: bool) -> Self {
        self.reveal_chevron = reveal;
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle = Some(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = self.density.section_header_height_for(self.first_section);
        let (pt, pb) = self.density.section_header_pad_tb(self.first_section);
        let hdr_key = self.key.unwrap_or_else(|| self.title.clone());
        let chevron_key = format!("{hdr_key}-chevron");
        let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
        let reveal_anim = if theme.reduce_motion {
            Anim::INSTANT
        } else {
            Curve::tween(0.12, Easing::EASE_OUT).into()
        };

        // Right-aligned `24pt` disclosure slot (`195:8503`, `T1-P1-07`: `11pt` chevron, hover-revealed).
        let chevron_slot = el()
            .size(24.0, (h - pt - pb).max(14.0))
            .center()
            .a11y_hidden()
            .child(
                icon(&MacIcon::CHEVRON_RIGHT, 11.0)
                    .key(chevron_key)
                    .color(palette.label_tertiary)
                    .icon_rotation(if self.collapsed { 0.0 } else { FRAC_PI_2 })
                    .motion(disc_spring)
                    .group_opacity(if self.reveal_chevron { 1.0 } else { 0.0 }, 1.0)
                    .group_motion(reveal_anim, reveal_anim)
                    .a11y_hidden(),
            );

        let mut hdr = row()
            .key(hdr_key)
            .w_full()
            .h(h)
            .pt(pt)
            .pb(pb)
            .pl(4.0)
            .pr(0.0)
            .gap(4.0)
            .center_y()
            .radius(5.0)
            .hover_group()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .label(self.title.clone())
            .child(
                text(self.title)
                    .font(self.density.section_header_text_style())
                    .color(palette.label_secondary)
                    .truncate()
                    .shrink(),
            )
            .child(el().grow(1.0).a11y_hidden());

        if let Some(cnt) = self.count {
            hdr = hdr.child(
                text(cnt)
                    .font(TextStyle::new(11.0, FONT_WEIGHT_MEDIUM).tabular_nums())
                    .color(palette.label_tertiary),
            );
        }
        if let Some(t) = self.trailing {
            hdr = hdr.child(t);
        }
        hdr = hdr.child(chevron_slot);

        if let Some(toggle) = self.toggle {
            toggle(hdr.hover(palette.fill_quaternary).hit())
                .role("button")
                .expanded(!self.collapsed)
                .focusable(false)
        } else {
            hdr.role("heading")
        }
    }
}
