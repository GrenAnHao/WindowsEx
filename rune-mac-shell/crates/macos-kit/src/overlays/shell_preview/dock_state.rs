//! Dock preview layout constants, cosine-bell fisheye math, and [`DockPreviewState`].

use std::f32::consts::PI;

use rune::Icon;

use crate::icons::MacIcon;
use crate::motion::{AnalyticSpring1D, SPRING_DOCK_ENVELOPE};
use crate::tokens::{DOCK_BOTTOM_MARGIN_DIP, DOCK_GAP_DIP, DOCK_PAD_X_DIP, DOCK_SLOT_W_DIP, MacAccent};

/// Resting square icon size inside [`super::MacDockPreview`] (`36.0 × 47.0` slot).
pub const DOCK_PREVIEW_ICON_SIZE_DIP: f32 = DOCK_SLOT_W_DIP;
/// Official resting horizontal gap between adjacent slots (`9.0 DIP`, `T3-P2-03`).
pub const DOCK_PREVIEW_ICON_GAP_DIP: f32 = DOCK_GAP_DIP;
/// Official outer symmetric horizontal end-cap padding inside the `55pt` Dock capsule (`8.0 DIP`).
pub const DOCK_PREVIEW_PAD_X_DIP: f32 = DOCK_PAD_X_DIP;
/// Vertical gap between icon bottom and `4×4` running dot inside each `36×47` slot.
pub const DOCK_PREVIEW_DOT_GAP_DIP: f32 = 3.0;
/// Official bottom margin below the `4×4` running dot inside the `55pt` capsule (`4.0 DIP`).
pub const DOCK_PREVIEW_PAD_BOTTOM_DIP: f32 = DOCK_BOTTOM_MARGIN_DIP;
/// Cosine-bell fisheye influence radius in DIPs.
pub const DOCK_PREVIEW_FISHEYE_RADIUS_DIP: f32 = 130.0;
/// Peak cosine-bell fisheye magnification factor.
pub const DOCK_PREVIEW_MAX_SCALE: f32 = 1.48;

/// Single icon slot inside [`super::MacDockPreview`].
#[derive(Clone, Debug)]
pub struct DockPreviewItem {
    pub id: String,
    pub label: String,
    pub icon: &'static Icon,
    pub accent: MacAccent,
    pub is_running: bool,
    pub is_active: bool,
}

impl DockPreviewItem {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        icon: &'static Icon,
        accent: MacAccent,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon,
            accent,
            is_running: false,
            is_active: false,
        }
    }

    pub fn running(mut self, running: bool) -> Self {
        self.is_running = running;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.is_active = active;
        if active {
            self.is_running = true;
        }
        self
    }
}

/// Evaluates the Dock cosine-bell magnification weight `w_i in [0.0, 1.0]` at horizontal distance
/// `dx_dip` with influence radius `radius_dip`:
/// `w_i = 0.5 * (1.0 + cos(pi * min(1.0, |dx_dip| / radius_dip)))`.
#[inline]
pub fn cosine_bell_weight(dx_dip: f32, radius_dip: f32) -> f32 {
    if !dx_dip.is_finite() || !radius_dip.is_finite() || radius_dip <= 0.0 {
        return 0.0;
    }
    let u = (dx_dip.abs() / radius_dip).min(1.0);
    0.5 * (1.0 + (PI * u).cos())
}

/// Computed per-slot transform under cosine-bell fisheye magnification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockPreviewSlotTransform {
    pub scale: f32,
    pub offset_x: f32,
    /// Strictly `0.0` so magnified icons grow upward from their bottom edge and running dots stay
    /// pinned on the flat bottom baseline.
    pub icon_offset_y: f32,
    pub dot_offset_y: f32,
}

/// Computes `(scale, offset_x, icon_offset_y = 0.0, dot_offset_y = 0.0)` for every slot center.
/// When `reduce_motion` is `true` or `pointer_x_in_pill` is `None`, every slot resolves to
/// `(scale = 1.0, offset_x = 0.0, icon_offset_y = 0.0, dot_offset_y = 0.0)`.
pub fn compute_dock_preview_fisheye(
    centers: &[f32],
    pointer_x_in_pill: Option<f32>,
    envelope_alpha: f32,
    icon_size_dip: f32,
    max_scale: f32,
    radius_dip: f32,
    reduce_motion: bool,
) -> Vec<DockPreviewSlotTransform> {
    let count = centers.len();
    if count == 0 {
        return Vec::new();
    }
    let rest = vec![
        DockPreviewSlotTransform {
            scale: 1.0,
            offset_x: 0.0,
            icon_offset_y: 0.0,
            dot_offset_y: 0.0,
        };
        count
    ];
    if reduce_motion {
        return rest;
    }
    let Some(px) = pointer_x_in_pill else {
        return rest;
    };
    let alpha = envelope_alpha.clamp(0.0, 1.0);
    let clamped_max = if max_scale.is_finite() {
        max_scale.clamp(1.0, 2.0)
    } else {
        DOCK_PREVIEW_MAX_SCALE
    };
    let gain = (clamped_max - 1.0) * alpha;
    if alpha <= 1e-4 || gain <= 1e-4 {
        return rest;
    }

    let icon_dip = if icon_size_dip.is_finite() && icon_size_dip > 0.0 {
        icon_size_dip
    } else {
        DOCK_PREVIEW_ICON_SIZE_DIP
    };

    let mut scales = Vec::with_capacity(count);
    let mut extras = Vec::with_capacity(count);
    let mut total_extra = 0.0_f32;
    for &cx in centers {
        let scale = 1.0 + gain * cosine_bell_weight(cx - px, radius_dip);
        let extra = icon_dip * (scale - 1.0);
        total_extra += extra;
        scales.push(scale);
        extras.push(extra);
    }

    let mut out = Vec::with_capacity(count);
    let mut prefix = 0.0_f32;
    for i in 0..count {
        let extra = extras[i];
        let offset_x = prefix + 0.5 * extra - 0.5 * total_extra;
        out.push(DockPreviewSlotTransform {
            scale: scales[i],
            offset_x,
            icon_offset_y: 0.0,
            dot_offset_y: 0.0,
        });
        prefix += extra;
    }
    out
}

/// Interactive state backing [`super::MacDockPreview`] (`SPRING_DOCK_ENVELOPE` + hover tracking).
#[derive(Clone, Debug)]
pub struct DockPreviewState {
    pub items: Vec<DockPreviewItem>,
    pub pointer_x_in_pill: Option<f32>,
    last_pointer_x: Option<f32>,
    pub hovered_index: Option<usize>,
    pub max_scale: f32,
    pub fisheye_radius_dip: f32,
    envelope: AnalyticSpring1D,
}

impl Default for DockPreviewState {
    fn default() -> Self {
        Self::new(Self::default_items())
    }
}

impl DockPreviewState {
    /// Sample macOS Dock items rendered purely via layered vector art.
    pub fn default_items() -> Vec<DockPreviewItem> {
        vec![
            DockPreviewItem::new("finder", "Finder", &MacIcon::FOLDER, MacAccent::Blue).active(true),
            DockPreviewItem::new("sparkles", "Launchpad", &MacIcon::SPARKLES, MacAccent::Purple),
            DockPreviewItem::new("docs", "Documents", &MacIcon::DOC, MacAccent::Cyan).running(true),
            DockPreviewItem::new("music", "Music", &MacIcon::PLAY, MacAccent::Pink).running(true),
            DockPreviewItem::new("settings", "Settings", &MacIcon::GEAR, MacAccent::Indigo),
            DockPreviewItem::new("trash", "Trash", &MacIcon::TRASH, MacAccent::Teal),
        ]
    }

    pub fn new(items: Vec<DockPreviewItem>) -> Self {
        Self {
            items,
            pointer_x_in_pill: None,
            last_pointer_x: None,
            hovered_index: None,
            max_scale: DOCK_PREVIEW_MAX_SCALE,
            fisheye_radius_dip: DOCK_PREVIEW_FISHEYE_RADIUS_DIP,
            envelope: AnalyticSpring1D::normalized(0.0),
        }
    }

    /// Computes resting center X of slot `idx` relative to the resting Dock pill left edge.
    #[inline]
    pub fn slot_center_x(idx: usize) -> f32 {
        DOCK_PREVIEW_PAD_X_DIP
            + idx as f32 * (DOCK_PREVIEW_ICON_SIZE_DIP + DOCK_PREVIEW_ICON_GAP_DIP)
            + DOCK_PREVIEW_ICON_SIZE_DIP * 0.5
    }

    /// Computes the resting pill width for `self.items.len()` slots.
    #[inline]
    pub fn resting_pill_width(&self) -> f32 {
        let n = self.items.len().max(1);
        DOCK_PREVIEW_PAD_X_DIP * 2.0
            + (n as f32) * DOCK_PREVIEW_ICON_SIZE_DIP
            + (n.saturating_sub(1) as f32) * DOCK_PREVIEW_ICON_GAP_DIP
    }

    /// Updates hover X relative to the resting pill's left edge and retargets `SPRING_DOCK_ENVELOPE`.
    /// Preserves `last_pointer_x` while decaying to `0.0` so shrink-out animates smoothly instead
    /// of snapping on pointer leave.
    pub fn set_hover_x(&mut self, x_in_pill: Option<f32>, reduce_motion: bool) {
        self.pointer_x_in_pill = x_in_pill.filter(|x| x.is_finite());
        if let Some(px) = self.pointer_x_in_pill {
            self.last_pointer_x = Some(px);
        } else if reduce_motion {
            self.last_pointer_x = None;
        }
        self.hovered_index = self.pointer_x_in_pill.and_then(|px| {
            self.items
                .iter()
                .enumerate()
                .min_by(|(a, _), (b, _)| {
                    (Self::slot_center_x(*a) - px)
                        .abs()
                        .total_cmp(&(Self::slot_center_x(*b) - px).abs())
                })
                .map(|(i, _)| i)
        });
        let target = if self.pointer_x_in_pill.is_some() && !reduce_motion {
            1.0
        } else {
            0.0
        };
        self.envelope.set_target_with_motion(target, reduce_motion);
    }

    /// Advances the fisheye envelope spring (`SPRING_DOCK_ENVELOPE`) by `dt` seconds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        let active = self
            .envelope
            .step_with_motion(SPRING_DOCK_ENVELOPE, dt, reduce_motion);
        if self.pointer_x_in_pill.is_none() && self.envelope.pos <= 0.002 && self.envelope.settled {
            self.last_pointer_x = None;
        }
        active
    }

    /// Snaps the fisheye envelope directly to `alpha` (useful for static snapshot previews).
    pub fn snap_envelope(&mut self, alpha: f32) {
        let clamped = alpha.clamp(0.0, 1.0);
        self.envelope.snap(clamped);
        if clamped <= 0.001 && self.pointer_x_in_pill.is_none() {
            self.last_pointer_x = None;
        }
    }

    #[inline]
    pub const fn envelope_alpha(&self) -> f32 {
        self.envelope.pos
    }

    #[inline]
    pub const fn is_settled(&self) -> bool {
        self.envelope.settled
    }

    /// Evaluates current per-slot fisheye transforms.
    pub fn transforms(&self, reduce_motion: bool) -> Vec<DockPreviewSlotTransform> {
        let centers: Vec<f32> = (0..self.items.len()).map(Self::slot_center_x).collect();
        let active_x = self.pointer_x_in_pill.or(self.last_pointer_x);
        compute_dock_preview_fisheye(
            &centers,
            active_x,
            self.envelope.pos,
            DOCK_PREVIEW_ICON_SIZE_DIP,
            self.max_scale,
            self.fisheye_radius_dip,
            reduce_motion,
        )
    }
}
