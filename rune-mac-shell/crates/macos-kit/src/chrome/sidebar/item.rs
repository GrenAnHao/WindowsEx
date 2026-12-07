use std::f32::consts::FRAC_PI_2;

use rune::{Color, El, Icon, Spring, Transition, Tx, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{
    GLASS_PRESS_ROW_SCALE, MacMotion, SPRING_DISCLOSURE, apply_glass_press_energize,
};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::{FigmaBlendMode, MacColorPalette};
use crate::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};

use super::metrics::{
    SIDEBAR_INDENT_PER_LEVEL_DIP, SIDEBAR_SELECTION_BLEED_X_DIP, SidebarRowDensity,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Selectable navigation item inside [`MacSidebar`] (`655:2306`, `4356:15307`, `T1-P1-06`).
pub struct MacSidebarItem {
    key: String,
    label: String,
    icon: Option<&'static Icon>,
    leading: Option<El>,
    badge: Option<String>,
    trailing: Option<El>,
    selected: bool,
    window_active: bool,
    depth: u8,
    expanded: Option<bool>,
    density: SidebarRowDensity,
    state: ControlState,
    actions: Vec<Apply>,
    expand_actions: Vec<Apply>,
}

impl MacSidebarItem {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            leading: None,
            badge: None,
            trailing: None,
            selected: false,
            window_active: true,
            depth: 0,
            expanded: None,
            density: SidebarRowDensity::Medium,
            state: ControlState::Rest,
            actions: Vec::new(),
            expand_actions: Vec::new(),
        }
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.badge = Some(count.to_string());
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Outline nesting depth (`depth * 12.0 DIP` indentation: `0 / 12 / 24 / 36 / 48`).
    pub fn depth(mut self, depth: u8) -> Self {
        self.depth = depth;
        self
    }

    /// Adds a folder disclosure arrow (`true` = expanded, `false` = collapsed).
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }

    pub fn on_toggle_expand<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.expand_actions
            .push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }


    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let h = self.density.row_height_dip();
        let sel_r = self.density.selection_radius_dip();
        let row_r = self.density.row_container_radius_dip();
        let icon_sz = self.density.icon_size_dip();
        let (icon_box_w, icon_box_h) = self.density.icon_box_dip();
        let disabled = self.state == ControlState::Disabled;

        let accent = theme.accent_color();
        let accent_vib = theme.accent_vibrant();

        let label_color = if disabled {
            palette.label_tertiary
        } else if !self.window_active {
            palette.sidebar_label_inactive
        } else {
            palette.label_primary
        };

        // Official `655:2306` (`T1-P1-06`): crisp `Accents - Vibrant/Blue` (no `0.20` gray mix).
        let icon_color = if disabled {
            palette.label_tertiary
        } else if !self.window_active {
            palette.sidebar_label_inactive
        } else {
            accent_vib
        };

        // Exact `12pt/level` indentation (`Level 0..4 => 0, 12, 24, 36, 48`), `pr = 2.0`, `gap = 4.0`.
        let indent = (self.depth as f32) * SIDEBAR_INDENT_PER_LEVEL_DIP;
        let non_selected_fill = if !self.selected && self.state == ControlState::Pressed {
            palette.fill_tertiary
        } else if !self.selected && self.state == ControlState::Hover {
            palette.fill_quaternary
        } else {
            Color::TRANSPARENT
        };

        let mut item_row = row()
            .key(self.key.clone())
            .role("listitem")
            .label(self.label.clone())
            .w_full()
            .h(h)
            .pl(indent)
            .pr(2.0)
            .gap(4.0)
            .center_y()
            .radius(row_r)
            .continuous_corners()
            .fill(non_selected_fill);

        if self.selected {
            item_row = item_row.child(build_item_selection_pill(
                &self.key,
                sel_r,
                self.window_active,
                accent,
                &palette,
                theme,
            ));
        }

        if let Some(exp) = self.expanded {
            item_row = item_row.child(build_item_disclosure(
                &self.key,
                exp,
                disabled,
                self.expand_actions,
                &palette,
                theme,
            ));
        }

        if let Some(lead) = self.leading {
            item_row = item_row.child(
                el().key(format!("{}-leading", self.key))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .child(lead),
            );
        } else if let Some(ic) = self.icon {
            item_row = item_row.child(
                el().key(format!("{}-icon", self.key))
                    .size(icon_box_w, icon_box_h)
                    .center()
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .a11y_hidden()
                    .child(icon(ic, icon_sz).color(icon_color)),
            );
        }

        item_row = item_row.child(
            text(self.label)
                .key(format!("{}-label", self.key))
                .font(self.density.item_text_style())
                .color(label_color)
                .transition(Transition::none())
                .motion(Spring::NONE)
                .truncate()
                .grow(1.0)
                .shrink(),
        );

        if let Some(b) = self.badge {
            item_row = item_row.child(
                text(b)
                    .key(format!("{}-badge", self.key))
                    .font(MacTypography::style(MacTextRole::Subheadline, false).tabular_nums())
                    .color(if self.selected {
                        palette.label_primary
                    } else {
                        palette.label_secondary
                    })
                    .transition(Transition::none())
                    .motion(Spring::NONE),
            );
        }
        if let Some(t) = self.trailing {
            item_row = item_row.child(
                el().key(format!("{}-trailing", self.key))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .child(t),
            );
        }

        wire_item_interaction(
            item_row,
            self.selected,
            self.state,
            disabled,
            sel_r,
            self.actions,
            &palette,
            theme,
        )
    }
}

/// Official `_Selection` (`4356:15307`, `T1-P1-06`): unified `r = 8.0pt`, `-4.0pt` horizontal
/// negative bleed, Vibrant `Fills - Vibrant/Tertiary` (Active) / `Quinary` (Inactive) via
/// `LinearBurn` (Light) / `LinearDodge` (Dark), with high-contrast / RT accessible fallback.
fn build_item_selection_pill(
    key: &str,
    sel_r: f32,
    window_active: bool,
    accent: Color,
    palette: &MacColorPalette,
    theme: &MacTheme,
) -> El {
    let mut sel_pill = el()
        .key(format!("{key}-selection"))
        .pin(
            Some(-SIDEBAR_SELECTION_BLEED_X_DIP),
            Some(0.0),
            Some(-SIDEBAR_SELECTION_BLEED_X_DIP),
            Some(0.0),
        )
        .radius(sel_r)
        .continuous_corners()
        .a11y_hidden();

    if theme.high_contrast {
        sel_pill = sel_pill
            .fill(accent.alpha(if window_active { 0.30 } else { 0.16 }))
            .border(theme.hairline_dip(), accent);
    } else {
        let vib_fill = if window_active {
            palette.fill_vibrant_tertiary
        } else {
            palette.fill_vibrant_quinary
        };
        let blend = if theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };
        sel_pill = apply_vibrant_blend(sel_pill, theme, vib_fill, blend);
    }
    sel_pill
}

fn build_item_disclosure(
    key: &str,
    exp: bool,
    disabled: bool,
    expand_actions: Vec<Apply>,
    palette: &MacColorPalette,
    theme: &MacTheme,
) -> El {
    let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
    let chev = icon(&MacIcon::CHEVRON_RIGHT, 10.0)
        .color(palette.label_secondary)
        .icon_rotation(if exp { FRAC_PI_2 } else { 0.0 })
        .motion(disc_spring);
    let mut disc = row()
        .key(format!("{key}-folder-disc"))
        .size(16.0, 16.0)
        .center()
        .radius(4.0);
    if !expand_actions.is_empty() && !disabled {
        disc = disc.hover(palette.fill_quaternary).hit().child(chev);
        for act in expand_actions {
            disc = act(disc);
        }
    } else {
        disc = disc.child(chev.a11y_hidden());
    }
    disc
}

#[allow(clippy::too_many_arguments)]
fn wire_item_interaction(
    mut item_row: El,
    selected: bool,
    state: ControlState,
    disabled: bool,
    sel_r: f32,
    actions: Vec<Apply>,
    palette: &MacColorPalette,
    theme: &MacTheme,
) -> El {
    if !disabled && !actions.is_empty() {
        if !selected {
            item_row = item_row.hover(palette.fill_quaternary);
        }
        item_row = apply_focus_ring_state(
            apply_glass_press_energize(
                item_row.hit().focusable(true).focus_selected(selected),
                GLASS_PRESS_ROW_SCALE,
                theme,
            ),
            state == ControlState::Focus,
            Some(sel_r),
            theme,
        );
        for act in actions {
            item_row = act(item_row);
        }
    } else if disabled {
        item_row = item_row.dim(0.60);
    }
    item_row
}
