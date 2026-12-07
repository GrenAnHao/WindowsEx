//! Pure-Rune `MacDockPreview` (`55pt` Liquid Glass capsule, vector artwork, fisheye slots).

use rune::{Color, El, Icon, PointerEvent, Tx, col, el, icon, row, text};

use crate::materials::{apply_density_glass, apply_elevation_shadow, apply_liquid_glass_dock};
use crate::motion::{GLASS_PRESS_DOCK_ICON_SCALE, apply_glass_press_energize};
use crate::theme::MacTheme;
use crate::tokens::{
    DOCK_CORNER_RADIUS_DIP, DOCK_DOT_SIZE_DIP, DOCK_HEIGHT_DIP, DOCK_SLOT_H_DIP, DOCK_SLOT_W_DIP,
    FloatingElevation, MacTextRole, MacTypography, OpticalDensityTier, srgb_rgba,
};

use super::dock_state::{
    DOCK_PREVIEW_DOT_GAP_DIP, DOCK_PREVIEW_ICON_GAP_DIP, DOCK_PREVIEW_ICON_SIZE_DIP,
    DOCK_PREVIEW_PAD_BOTTOM_DIP, DOCK_PREVIEW_PAD_X_DIP, DockPreviewItem, DockPreviewSlotTransform,
    DockPreviewState,
};

static DOCK_ART_FINDER: Icon = Icon {
    name: "dock-art-finder",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#1D88FF"/><path d="M19.2 0H36v36H16.2c1.1-5.8 2.2-12.5 2.0-17.6h-3.6c.4-6.4 2.1-13.2 4.6-18.4z" fill="#77D0FF"/><path d="M12.2 12.2v3.6M23.8 12.2v3.6" fill="none" stroke="#103668" stroke-width="2.1" stroke-linecap="round"/><path d="M10.4 23.2c2.2 2.4 5.0 3.6 7.6 3.6 2.7 0 5.5-1.2 7.6-3.6" fill="none" stroke="#103668" stroke-width="2.1" stroke-linecap="round"/><path d="M19.0 18.2h-3.2c.2-4.6 1.5-9.8 3.2-14.2" fill="none" stroke="#0E4A8F" stroke-width="1.2" opacity="0.45" stroke-linecap="round"/>"##,
};

static DOCK_ART_LAUNCHPAD: Icon = Icon {
    name: "dock-art-launchpad",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#2A2F42"/><rect x="6" y="6" width="6.5" height="6.5" rx="2" fill="#FF5E7E"/><rect x="14.75" y="6" width="6.5" height="6.5" rx="2" fill="#FF9F38"/><rect x="23.5" y="6" width="6.5" height="6.5" rx="2" fill="#FFD43B"/><rect x="6" y="14.75" width="6.5" height="6.5" rx="2" fill="#34D399"/><rect x="14.75" y="14.75" width="6.5" height="6.5" rx="2" fill="#38BDF8"/><rect x="23.5" y="14.75" width="6.5" height="6.5" rx="2" fill="#6366F1"/><rect x="6" y="23.5" width="6.5" height="6.5" rx="2" fill="#C084FC"/><rect x="14.75" y="23.5" width="6.5" height="6.5" rx="2" fill="#F472B6"/><rect x="23.5" y="23.5" width="6.5" height="6.5" rx="2" fill="#2DD4BF"/>"##,
};

static DOCK_ART_DOCS: Icon = Icon {
    name: "dock-art-docs",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#E9F2FF"/><path d="M10.5 6.5h10.2l5.8 5.8v16.7a2 2 0 0 1-2 2h-14a2 2 0 0 1-2-2v-20.5a2 2 0 0 1 2-2z" fill="#FFFFFF" stroke="#BFD6F6" stroke-width="1.1"/><path d="M20.7 6.5v5.8h5.8" fill="#D4E5FF"/><path d="M12.2 15.8h11.6M12.2 20.0h11.6M12.2 24.2h7.6" fill="none" stroke="#3B82F6" stroke-width="1.8" stroke-linecap="round" opacity="0.82"/>"##,
};

static DOCK_ART_MUSIC: Icon = Icon {
    name: "dock-art-music",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#FA2C57"/><circle cx="13.0" cy="24.2" r="3.4" fill="#FFFFFF"/><circle cx="22.8" cy="22.0" r="3.4" fill="#FFFFFF"/><path d="M15.4 23.8V12.2l9.8-2.4v11.8" fill="none" stroke="#FFFFFF" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M15.4 15.2l9.8-2.4" fill="none" stroke="#FFFFFF" stroke-width="2.1" stroke-linecap="round"/>"##,
};

static DOCK_ART_SETTINGS: Icon = Icon {
    name: "dock-art-settings",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#5D6475"/><circle cx="18" cy="18" r="11.4" fill="#A8B0C0" stroke="#E4E8F0" stroke-width="1.3"/><circle cx="18" cy="18" r="7.4" fill="#3D4352" stroke="#D5DCE8" stroke-width="1.2"/><path d="M18 8.0v3.2M18 24.8v3.2M8.0 18h3.2M24.8 18h3.2M10.9 10.9l2.3 2.3M22.8 22.8l2.3 2.3M25.1 10.9l-2.3 2.3M13.2 22.8l-2.3 2.3" fill="none" stroke="#F4F6FA" stroke-width="2.0" stroke-linecap="round"/><circle cx="18" cy="18" r="3.4" fill="#E8ECF4"/>"##,
};

static DOCK_ART_TRASH: Icon = Icon {
    name: "dock-art-trash",
    view: 36.0,
    body: r##"<rect x="0" y="0" width="36" height="36" rx="9" fill="#364152"/><path d="M9.6 10.4h16.8l-1.8 17.8a2.2 2.2 0 0 1-2.2 2.0h-8.8a2.2 2.2 0 0 1-2.2-2.0L9.6 10.4z" fill="#D9E2EE" stroke="#FFFFFF" stroke-width="1.1"/><ellipse cx="18" cy="10.4" rx="8.4" ry="2.2" fill="#EEF3FA" stroke="#9AA8BC" stroke-width="1.0"/><path d="M13.6 14.4l.8 12.2M18.0 14.4v12.4M22.4 14.4l-.8 12.2" fill="none" stroke="#6E7C91" stroke-width="1.4" stroke-linecap="round"/>"##,
};

fn dock_app_artwork(id: &str) -> Option<&'static Icon> {
    match id {
        "finder" => Some(&DOCK_ART_FINDER),
        "sparkles" | "launchpad" => Some(&DOCK_ART_LAUNCHPAD),
        "docs" | "documents" => Some(&DOCK_ART_DOCS),
        "music" => Some(&DOCK_ART_MUSIC),
        "settings" => Some(&DOCK_ART_SETTINGS),
        "trash" => Some(&DOCK_ART_TRASH),
        _ => None,
    }
}

/// Pure-Rune macOS 27.0.2 Dock preview (`55pt` Liquid Glass pill via [`apply_liquid_glass_dock`],
/// `r = 15pt`, `gap = 9pt`, `pad_x = 8pt`, `pad_bottom = 4pt`, `36×47` slots, cosine-bell fisheye
/// magnification strictly on icons while keeping `4×4` running dots pinned on a flat baseline).
pub struct MacDockPreview {
    key: Option<String>,
    state: DockPreviewState,
    interactive_tooltip: bool,
    headroom_dip: f32,
}

impl Default for MacDockPreview {
    fn default() -> Self {
        Self::new(DockPreviewState::default())
    }
}

impl MacDockPreview {
    pub fn new(state: DockPreviewState) -> Self {
        let headroom = (DOCK_PREVIEW_ICON_SIZE_DIP * state.max_scale + 36.0).max(88.0);
        Self {
            key: None,
            state,
            interactive_tooltip: true,
            headroom_dip: headroom,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn show_tooltip(mut self, show: bool) -> Self {
        self.interactive_tooltip = show;
        self
    }

    /// Snaps a static hover position at `slot_index` for deterministic visual snapshots.
    pub fn hovered_slot(mut self, slot_index: Option<usize>) -> Self {
        if let Some(idx) = slot_index {
            if idx < self.state.items.len() {
                self.state
                    .set_hover_x(Some(DockPreviewState::slot_center_x(idx)), false);
                self.state.snap_envelope(1.0);
            }
        } else {
            self.state.set_hover_x(None, true);
        }
        self
    }

    /// Builds a declarative static/snapshot Dock preview tree (or bind handlers via [`Self::build_interactive`]).
    pub fn build(self, theme: &MacTheme) -> El {
        self.build_internal(theme)
    }

    /// Builds an interactive Dock preview tree wired to a Rune state `S` via `lens` so pointer
    /// sweeps drive real-time cosine-bell fisheye magnification.
    pub fn build_interactive<S: 'static>(
        self,
        theme: &MacTheme,
        lens: impl Fn(&mut S) -> &mut DockPreviewState + Clone + 'static,
    ) -> El {
        let tree = self.build_internal(theme);
        let reduce_motion = theme.reduce_motion;
        let resting_w = self.state.resting_pill_width();
        let canvas_w = resting_w
            + DOCK_PREVIEW_ICON_SIZE_DIP * (self.state.max_scale - 1.0) * 4.0
            + 32.0;
        let pill_left_base = (canvas_w - resting_w) * 0.5;
        let lens_move = lens.clone();
        let lens_leave = lens;
        tree.hit()
            .on_pointer_move_local(move |s: &mut S, ev: PointerEvent, tx: &mut Tx| {
                let st = lens_move(s);
                let px_in_pill = ev.x - pill_left_base;
                st.set_hover_x(Some(px_in_pill), reduce_motion);
                tx.instant();
            })
            .on_hover_change(move |s: &mut S, inside: bool, tx: &mut Tx| {
                if !inside {
                    let st = lens_leave(s);
                    st.set_hover_x(None, reduce_motion);
                    tx.instant();
                }
            })
    }

    fn build_internal(&self, theme: &MacTheme) -> El {
        let transforms = self.state.transforms(theme.reduce_motion);
        let resting_w = self.state.resting_pill_width();
        let total_extra: f32 = transforms
            .iter()
            .map(|t| DOCK_PREVIEW_ICON_SIZE_DIP * (t.scale - 1.0))
            .sum();
        let pill_w = resting_w + total_extra;
        let canvas_w = resting_w
            + DOCK_PREVIEW_ICON_SIZE_DIP * (self.state.max_scale - 1.0) * 4.0
            + 32.0;
        let pill_x = (canvas_w - pill_w) * 0.5;
        let pill_y = (self.headroom_dip - DOCK_HEIGHT_DIP).max(0.0);

        // Official macOS 27 `Dock` Liquid Glass optical preset (`apply_liquid_glass_dock`,
        // `DOCK_CORNER_RADIUS_DIP = 15.0`, `T3-P2-03`).
        let mut pill_bg = el()
            .key("mac-dock-preview-pill")
            .motion(rune::Spring::NONE)
            .absolute(pill_x, pill_y)
            .size(pill_w, DOCK_HEIGHT_DIP);
        pill_bg = apply_liquid_glass_dock(pill_bg, theme, DOCK_CORNER_RADIUS_DIP);
        pill_bg = apply_elevation_shadow(pill_bg, FloatingElevation::Popover, theme.dark);

        let resting_x = (canvas_w - resting_w) * 0.5;
        let mut slots_row = row()
            .key("mac-dock-preview-slots")
            .motion(rune::Spring::NONE)
            .absolute(resting_x, pill_y)
            .size(resting_w, DOCK_HEIGHT_DIP)
            .pl(DOCK_PREVIEW_PAD_X_DIP)
            .pr(DOCK_PREVIEW_PAD_X_DIP)
            .pt((DOCK_HEIGHT_DIP - DOCK_SLOT_H_DIP - DOCK_PREVIEW_PAD_BOTTOM_DIP).max(0.0))
            .pb(DOCK_PREVIEW_PAD_BOTTOM_DIP)
            .gap(DOCK_PREVIEW_ICON_GAP_DIP)
            .items_end();

        let dot_color = if theme.dark || theme.reduce_transparency {
            Color::WHITE.alpha(0.85)
        } else {
            srgb_rgba(24, 24, 28, 0.78)
        };

        for (idx, item) in self.state.items.iter().enumerate() {
            let t = slot_transform_at(&transforms, idx);
            slots_row = slots_row.child(build_dock_preview_slot(item, t, dot_color, theme));
        }

        let mut root = el()
            .role("toolbar")
            .label(theme.tr("Dock Preview", "程序坞预览"))
            .size(canvas_w, self.headroom_dip)
            .child(pill_bg)
            .child(slots_row);

        if let Some(key) = &self.key {
            root = root.key(key.clone());
        }

        if self.interactive_tooltip
            && let Some(hovered_idx) = self.state.hovered_index
            && hovered_idx < self.state.items.len()
        {
            let hovered = &self.state.items[hovered_idx];
            let t = slot_transform_at(&transforms, hovered_idx);
            root = root.child(build_dock_hover_tooltip(
                hovered,
                hovered_idx,
                t,
                resting_x,
                pill_y,
                theme,
            ));
        }

        root
    }
}

fn slot_transform_at(transforms: &[DockPreviewSlotTransform], idx: usize) -> DockPreviewSlotTransform {
    transforms.get(idx).copied().unwrap_or(DockPreviewSlotTransform {
        scale: 1.0,
        offset_x: 0.0,
        icon_offset_y: 0.0,
        dot_offset_y: 0.0,
    })
}

fn build_dock_preview_slot(
    item: &DockPreviewItem,
    t: DockPreviewSlotTransform,
    dot_color: Color,
    theme: &MacTheme,
) -> El {
    let c0 = item.accent.color(theme.dark, theme.high_contrast);
    let c1 = item.accent.vibrant(theme.dark, theme.high_contrast);
    let gloss = el()
        .pin(Some(1.0), Some(1.0), Some(1.0), None)
        .h(14.0)
        .radius(8.0)
        .gradient(Color::WHITE.alpha(0.28), Color::TRANSPARENT)
        .a11y_hidden();
    let mut tile_base = el()
        .key(format!("mac-dock-preview-icon-{}", item.id))
        .motion(rune::Spring::NONE)
        .role("button")
        .label(item.label.clone())
        .size(DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_ICON_SIZE_DIP)
        .radius(9.0)
        .continuous_corners()
        .center()
        .border_gradient(
            theme.hairline_dip(),
            Color::WHITE.alpha(0.42),
            Color::WHITE.alpha(0.10),
        )
        .box_shadow(rune::Shadow::core_animation(
            0.0,
            2.5,
            5.0,
            Color::BLACK.alpha(0.28),
        ))
        // Magnify strictly upward from bottom-center without shifting the dot below.
        .origin(0.5, 1.0)
        .scale(t.scale)
        .offset(t.offset_x, t.icon_offset_y);
    if let Some(art) = dock_app_artwork(&item.id) {
        tile_base = tile_base.child(
            el().size(DOCK_PREVIEW_ICON_SIZE_DIP, DOCK_PREVIEW_ICON_SIZE_DIP)
                .radius(9.0)
                .continuous_corners()
                .clip_rounded(9.0)
                .center()
                .child(icon(art, DOCK_PREVIEW_ICON_SIZE_DIP))
                .child(gloss),
        );
    } else {
        tile_base = tile_base
            .gradient(c0, c1)
            .child(gloss)
            .child(icon(item.icon, 20.0).color(Color::WHITE));
    }
    let tile = apply_glass_press_energize(tile_base, GLASS_PRESS_DOCK_ICON_SCALE, theme);

    let dot = el()
        .key(format!("mac-dock-preview-dot-{}", item.id))
        .motion(rune::Spring::NONE)
        .size(DOCK_DOT_SIZE_DIP, DOCK_DOT_SIZE_DIP)
        .radius(DOCK_DOT_SIZE_DIP * 0.5)
        .fill(dot_color)
        .opacity(if item.is_running { 1.0 } else { 0.0 })
        .offset(t.offset_x, t.dot_offset_y);

    col()
        .key(format!("mac-dock-preview-slot-{}", item.id))
        .size(DOCK_SLOT_W_DIP, DOCK_SLOT_H_DIP)
        .justify_end()
        .items_center()
        .gap(DOCK_PREVIEW_DOT_GAP_DIP)
        .child(tile)
        .child(dot)
}

fn build_dock_hover_tooltip(
    hovered: &DockPreviewItem,
    hovered_idx: usize,
    t: DockPreviewSlotTransform,
    resting_x: f32,
    pill_y: f32,
    theme: &MacTheme,
) -> El {
    let cx = resting_x + DockPreviewState::slot_center_x(hovered_idx) + t.offset_x;
    let icon_top = pill_y
        + (DOCK_HEIGHT_DIP - DOCK_SLOT_H_DIP)
        + (DOCK_SLOT_H_DIP - DOCK_PREVIEW_DOT_GAP_DIP - DOCK_DOT_SIZE_DIP)
        - DOCK_PREVIEW_ICON_SIZE_DIP * t.scale;
    let tip_y = (icon_top - 30.0).max(2.0);
    let tip_palette = theme.palette();
    row()
        .key("mac-dock-preview-tooltip")
        .absolute((cx - 60.0).max(0.0), tip_y)
        .w(120.0)
        .h(22.0)
        .center()
        .transition(rune::Transition::none())
        .instant_changes()
        .child(apply_density_glass(
            row()
                .h(20.0)
                .px(9.0)
                .center()
                .radius(8.0)
                .child(
                    text(hovered.label.as_str())
                        .font(MacTypography::single_line(MacTextRole::Caption1, true))
                        .color(tip_palette.label_primary),
                ),
            OpticalDensityTier::FloatingMenuAndPopover,
            8.0,
            None,
            theme,
        ))
}
