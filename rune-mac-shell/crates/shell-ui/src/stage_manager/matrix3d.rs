//! Left/Right edge-pivoted single-axis 3D perspective projection (`P(d=1000) * Ry(theta)`).
//!
//! All coordinates are expressed in unified logical DIPs. Vertex positions are emitted in
//! un-divided homogeneous clip coordinates `(clip_x, clip_y, clip_z, w_clip)` so the GPU
//! rasterizer performs true perspective-correct UV interpolation without diagonal affine seams.

use serde::{Deserialize, Serialize};

/// Fixed perspective viewing distance in DIPs (`d = 460.0`, producing crisp macOS 3D trapezoidal
/// foreshortening `left_h / right_h >= 1.065` at `±15°`).
pub const STAGE_PERSPECTIVE_D_DIP: f32 = 460.0;
/// Resting sidebar group slot container width in DIPs (`150.0`).
pub const STAGE_SLOT_WIDTH_DIP: f32 = 150.0;
/// Resting sidebar group slot container height in DIPs (`110.0`).
pub const STAGE_SLOT_HEIGHT_DIP: f32 = 110.0;
/// Fixed width of the compact expanded `StageSidebarWindow` in DIPs (`192.0`, never fullscreen!).
pub const STAGE_SIDEBAR_WINDOW_WIDTH_DIP: f32 = 192.0;
/// Outer horizontal margin inside `StageSidebarWindow` before the slot rectangle (`16.0`).
pub const STAGE_SLOT_OUTER_MARGIN_DIP: f32 = 16.0;
/// Collapsed glass wake-strip width when large desktop windows occlude the sidebar band (`14.0`).
pub const STAGE_SIDEBAR_WAKE_STRIP_WIDTH_DIP: f32 = 14.0;
/// Collapsed glass wake-strip height when occluded (`160.0`).
pub const STAGE_SIDEBAR_WAKE_STRIP_HEIGHT_DIP: f32 = 160.0;
/// Nominal vertical pitch per visible sidebar slot inside `StageSidebarWindow` (`124.0`).
pub const STAGE_SIDEBAR_SLOT_PITCH_DIP: f32 = 124.0;
/// Horizontal inset from the outer screen-facing slot edge to the Y rotation pivot (`12.0`).
pub const STAGE_PIVOT_INSET_DIP: f32 = 12.0;
/// Vertical gap between stacked sidebar group slots (`14.0`).
pub const STAGE_SLOT_GAP_DIP: f32 = 14.0;
/// Hysteresis hit padding inflated around the currently hovered static slot AABB (`+4.0`).
pub const STAGE_HOVER_HYSTERESIS_PAD_DIP: f32 = 4.0;
/// Safety band width in DIPs used for auto-hide occlusion detection (`185.0`).
pub const STAGE_SIDEBAR_OCCLUSION_BAND_DIP: f32 = 185.0;
/// Minimum `w_clip` clamp protecting perspective projection near extreme Z offsets.
pub const STAGE_MIN_W_CLIP: f32 = 0.18;

/// Screen edge to which a monitor's Stage Manager sidebar docks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SidebarEdge {
    #[default]
    Left,
    Right,
}

impl SidebarEdge {
    /// Directional sign (`+1.0` when docked left, `-1.0` when mirrored right).
    #[inline]
    pub const fn dir(self) -> f32 {
        match self {
            Self::Left => 1.0,
            Self::Right => -1.0,
        }
    }
}

/// 2D axis-aligned rectangle in logical DIPs.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect2D {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect2D {
    #[inline]
    pub const fn from_xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    #[inline]
    pub const fn width(self) -> f32 {
        let w = self.right - self.left;
        if w > 0.0 { w } else { 0.0 }
    }

    #[inline]
    pub const fn height(self) -> f32 {
        let h = self.bottom - self.top;
        if h > 0.0 { h } else { 0.0 }
    }

    #[inline]
    pub const fn center_x(self) -> f32 {
        0.5 * (self.left + self.right)
    }

    #[inline]
    pub const fn center_y(self) -> f32 {
        0.5 * (self.top + self.bottom)
    }

    #[inline]
    pub const fn expanded(self, pad: f32) -> Self {
        Self {
            left: self.left - pad,
            top: self.top - pad,
            right: self.right + pad,
            bottom: self.bottom + pad,
        }
    }

    #[inline]
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    #[inline]
    pub fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }
}

/// Group-level 3D pose parameters around its edge-anchored pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupPose3D {
    pub pivot: [f32; 3],
    pub theta_y_rad: f32,
    pub group_scale: f32,
    pub group_tx: f32,
}

/// Computes the edge-anchored 3D rotation pivot for a `160 × 120 DIP` slot container.
#[inline]
pub fn compute_group_pivot(slot_rect: Rect2D, edge: SidebarEdge) -> [f32; 3] {
    let px = match edge {
        SidebarEdge::Left => slot_rect.left + STAGE_PIVOT_INSET_DIP,
        SidebarEdge::Right => slot_rect.right - STAGE_PIVOT_INSET_DIP,
    };
    [px, slot_rect.center_y(), 0.0]
}

/// Evaluates resting (`hover_t = 0.0`) to hovered (`hover_t = 1.0`) group pose around `pivot`.
#[inline]
pub fn compute_group_pose(slot_rect: Rect2D, edge: SidebarEdge, hover_t: f32) -> GroupPose3D {
    let t = hover_t.clamp(0.0, 1.0);
    let dir = edge.dir();
    let theta_deg = dir * (15.0 + (8.5 - 15.0) * t);
    GroupPose3D {
        pivot: compute_group_pivot(slot_rect, edge),
        theta_y_rad: theta_deg.to_radians(),
        group_scale: 1.0 + 0.05 * t,
        group_tx: dir * 6.0 * t,
    }
}

/// Display state of the compact per-monitor `StageSidebarWindow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarWindowMode {
    Hidden,
    WakeStrip,
    Expanded,
}

/// Compact monitor-local bounding box (DIPs) of `StageSidebarWindow`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarWindowBoundsDip {
    pub mode: SidebarWindowMode,
    pub rect_dip: Rect2D,
}

#[inline]
pub const fn sidebar_slot_gap_dip(slot_count: usize) -> f32 {
    if slot_count <= 4 { 12.0 } else { 10.0 }
}

/// Computes adaptive per-slot height inside the sidebar:
/// - `1..=4` groups: `120.0 DIP` (clamped if constrained by very short displays)
/// - `5..=6` groups: smoothly compressed into `86.0..=100.0 DIP` to fit `[menubar..dock]`.
#[inline]
pub fn adaptive_sidebar_slot_height_dip(slot_count: usize, avail_h_dip: f32) -> f32 {
    let count = slot_count.clamp(1, 6);
    let gap = sidebar_slot_gap_dip(count);
    let per_slot = ((avail_h_dip - 36.0 - ((count.saturating_sub(1)) as f32) * gap) / count as f32)
        .max(48.0);
    match count {
        1..=4 => 120.0_f32.min(per_slot).max(48.0),
        5 => per_slot.clamp(86.0, 100.0).min(per_slot),
        _ => per_slot.clamp(86.0, 96.0).min(per_slot),
    }
}

/// Computes exact integer physical-pixel SwapChain dimensions for `view_w_dip x view_h_dip`
/// at `dpi_scale` (e.g. `1706.6667 x 960.0 @ 1.5x => 2560 x 1440`, eliminating stretch blur).
#[inline]
pub fn compute_physical_swapchain_size(
    view_w_dip: f32,
    view_h_dip: f32,
    dpi_scale: f32,
) -> (u32, u32) {
    let s = dpi_scale.max(0.5);
    (
        (view_w_dip.max(1.0) * s).round().max(8.0) as u32,
        (view_h_dip.max(1.0) * s).round().max(8.0) as u32,
    )
}

/// Computes the exact monitor-local bounding rectangle for `StageSidebarWindow`:
/// - `visible_slot_count == 0` -> `Hidden` (`SW_HIDE`)
/// - `auto_hidden_occluded` -> `WakeStrip` (`14 × 160 DIP` along `edge`, vertically centered inside safe Y)
/// - otherwise -> `Expanded` (`184 × desired_h` up to `6` visible slots, clamped to `[menubar_bottom + 8, dock_top - 8]`)
pub fn compute_sidebar_window_bounds_dip(
    monitor_rect_dip: Rect2D,
    menubar_bottom_dip: f32,
    dock_top_dip: f32,
    edge: SidebarEdge,
    visible_slot_count: usize,
    auto_hidden_occluded: bool,
) -> SidebarWindowBoundsDip {
    let mon_w = monitor_rect_dip.width().max(1.0);
    let mon_h = monitor_rect_dip.height().max(1.0);
    let safe_top = (menubar_bottom_dip + 8.0 - monitor_rect_dip.top).clamp(8.0, mon_h - 48.0);
    let safe_bot = (dock_top_dip - 8.0 - monitor_rect_dip.top)
        .min(mon_h - 8.0)
        .max(safe_top + 48.0);
    let safe_h = (safe_bot - safe_top).max(1.0);

    let count = visible_slot_count.min(super::fsm_types::STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
    if count == 0 {
        return SidebarWindowBoundsDip {
            mode: SidebarWindowMode::Hidden,
            rect_dip: Rect2D::default(),
        };
    }

    if auto_hidden_occluded {
        let strip_w = STAGE_SIDEBAR_WAKE_STRIP_WIDTH_DIP.min(mon_w);
        let strip_h = STAGE_SIDEBAR_WAKE_STRIP_HEIGHT_DIP.min(safe_h);
        let x = match edge {
            SidebarEdge::Left => 0.0,
            SidebarEdge::Right => (mon_w - strip_w).max(0.0),
        };
        let y = safe_top + (safe_h - strip_h) * 0.5;
        return SidebarWindowBoundsDip {
            mode: SidebarWindowMode::WakeStrip,
            rect_dip: Rect2D::from_xywh(x, y, strip_w, strip_h),
        };
    }

    let win_w = STAGE_SIDEBAR_WINDOW_WIDTH_DIP.min(mon_w);
    let slot_h = adaptive_sidebar_slot_height_dip(count, safe_h);
    let gap = sidebar_slot_gap_dip(count);
    let desired_h = (count as f32) * slot_h + ((count.saturating_sub(1)) as f32) * gap + 42.0;
    let win_h = desired_h.min(safe_h);
    let x = match edge {
        SidebarEdge::Left => 0.0,
        SidebarEdge::Right => (mon_w - win_w).max(0.0),
    };
    let y = safe_top + (safe_h - win_h) * 0.5;
    SidebarWindowBoundsDip {
        mode: SidebarWindowMode::Expanded,
        rect_dip: Rect2D::from_xywh(x, y, win_w, win_h),
    }
}

/// Computes `1..=6` local slot rectangles centered inside `StageSidebarWindow`'s
/// local coordinate space `[0..win_w_dip, 0..win_h_dip]`.
pub fn compute_sidebar_local_slot_rects(
    win_w_dip: f32,
    win_h_dip: f32,
    edge: SidebarEdge,
    slot_count: usize,
) -> Vec<Rect2D> {
    if slot_count == 0 || win_w_dip <= 0.0 || win_h_dip <= 0.0 {
        return Vec::new();
    }
    let count = slot_count.min(super::fsm_types::STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
    let gap = sidebar_slot_gap_dip(count);
    let slot_h = adaptive_sidebar_slot_height_dip(count, win_h_dip);
    let slot_w = STAGE_SLOT_WIDTH_DIP.min((win_w_dip - STAGE_SLOT_OUTER_MARGIN_DIP - 8.0).max(80.0));
    let total_h = (count as f32) * slot_h + ((count.saturating_sub(1)) as f32) * gap;
    let start_y = ((win_h_dip - total_h) * 0.5).max(8.0);
    let x = match edge {
        SidebarEdge::Left => STAGE_SLOT_OUTER_MARGIN_DIP,
        SidebarEdge::Right => (win_w_dip - STAGE_SLOT_OUTER_MARGIN_DIP - slot_w).max(0.0),
    };
    (0..count)
        .map(|i| {
            let y = start_y + (i as f32) * (slot_h + gap);
            Rect2D::from_xywh(x, y, slot_w, slot_h)
        })
        .collect()
}

/// Computes vertically centered static slot rectangles across `[safe_top_dip, safe_bottom_dip]` (`1..=6` slots).
pub fn compute_sidebar_slot_rects(
    view_w_dip: f32,
    safe_top_dip: f32,
    safe_bottom_dip: f32,
    edge: SidebarEdge,
    slot_count: usize,
) -> Vec<Rect2D> {
    if slot_count == 0 || view_w_dip <= 0.0 || safe_bottom_dip <= safe_top_dip {
        return Vec::new();
    }
    let count = slot_count.min(super::fsm_types::STAGE_SIDEBAR_MAX_VISIBLE_GROUPS);
    let avail_h = safe_bottom_dip - safe_top_dip;
    let gap = sidebar_slot_gap_dip(count);
    let slot_h = adaptive_sidebar_slot_height_dip(count, avail_h);
    let total_h = (count as f32) * slot_h + ((count.saturating_sub(1)) as f32) * gap;
    let start_y = (safe_top_dip + (avail_h - total_h) * 0.5).max(safe_top_dip + 8.0);
    let x = match edge {
        SidebarEdge::Left => STAGE_SLOT_OUTER_MARGIN_DIP,
        SidebarEdge::Right => (view_w_dip - STAGE_SLOT_OUTER_MARGIN_DIP - STAGE_SLOT_WIDTH_DIP).max(0.0),
    };
    (0..count)
        .map(|i| {
            let y = start_y + (i as f32) * (slot_h + gap);
            Rect2D::from_xywh(x, y, STAGE_SLOT_WIDTH_DIP, slot_h)
        })
        .collect()
}

/// Projects a pivot-relative local 3D point `(dx, dy, dz)` directly into **un-divided**
/// homogeneous clip coordinates `(clip_x, clip_y, clip_z, w_clip)`.
#[inline]
pub fn project_local_vertex_to_clip(
    local_rel_pivot: [f32; 3],
    pose: GroupPose3D,
    view_w_dip: f32,
    view_h_dip: f32,
) -> [f32; 4] {
    let s = pose.group_scale;
    let sx = local_rel_pivot[0] * s;
    let sy = local_rel_pivot[1] * s;
    let sz = local_rel_pivot[2] * s;

    let (sin_y, cos_y) = pose.theta_y_rad.sin_cos();
    let x1 = sx * cos_y + sz * sin_y + pose.group_tx;
    let y1 = sy;
    let z1 = -sx * sin_y + sz * cos_y;

    let w_clip = (1.0 - z1 / STAGE_PERSPECTIVE_D_DIP).max(STAGE_MIN_W_CLIP);
    let xh = pose.pivot[0] * w_clip + x1;
    let yh = pose.pivot[1] * w_clip + y1;

    let vw = view_w_dip.max(1.0);
    let vh = view_h_dip.max(1.0);
    [
        2.0 * xh / vw - w_clip,
        w_clip - 2.0 * yh / vh,
        0.5 * w_clip,
        w_clip,
    ]
}

/// Evaluates the explicit-uniform vertex shader projection used by `card_3d.wgsl` and
/// `CARD_3D_HLSL` (`1:1` free of CPU/GPU matrix transpose discrepancies).
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn project_explicit_3d_vertex(
    local_pos: [f32; 2],
    card_center: [f32; 3],
    pivot: [f32; 2],
    group_trans: [f32; 2],
    group_scale: f32,
    rot_y_rad: f32,
    perspective_d: f32,
    view_w_dip: f32,
    view_h_dip: f32,
) -> [f32; 4] {
    let rel_x = (card_center[0] + local_pos[0] - pivot[0]) * group_scale;
    let rel_y = (card_center[1] + local_pos[1] - pivot[1]) * group_scale;
    let rel_z = card_center[2] * group_scale;

    let (s, c) = rot_y_rad.sin_cos();
    let x_rot = rel_x * c + rel_z * s;
    let y_rot = rel_y;
    let z_rot = -rel_x * s + rel_z * c;

    let persp = perspective_d.max(60.0);
    let w_p = (1.0 - z_rot / persp).max(STAGE_MIN_W_CLIP);
    let x_scr_w = (pivot[0] + group_trans[0]) * w_p + x_rot;
    let y_scr_w = (pivot[1] + group_trans[1]) * w_p + y_rot;

    let vw = view_w_dip.max(1.0);
    let vh = view_h_dip.max(1.0);
    [
        (x_scr_w / vw) * 2.0 - w_p,
        w_p - (y_scr_w / vh) * 2.0,
        0.5 * w_p,
        w_p,
    ]
}

/// Transposes a row-major `4×4` matrix into GPU column-major storage `[col0, col1, col2, col3]`.
#[inline]
pub const fn transpose_4x4(row_major: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    [
        [row_major[0][0], row_major[1][0], row_major[2][0], row_major[3][0]],
        [row_major[0][1], row_major[1][1], row_major[2][1], row_major[3][1]],
        [row_major[0][2], row_major[1][2], row_major[2][2], row_major[3][2]],
        [row_major[0][3], row_major[1][3], row_major[2][3], row_major[3][3]],
    ]
}

/// Multiplies a column-major `4×4` GPU matrix `[col0, col1, col2, col3]` by column vector `v`.
#[inline]
pub fn mul_mat4_col_major(col_major: [[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
    [
        col_major[0][0] * v[0] + col_major[1][0] * v[1] + col_major[2][0] * v[2] + col_major[3][0] * v[3],
        col_major[0][1] * v[0] + col_major[1][1] * v[1] + col_major[2][1] * v[2] + col_major[3][1] * v[3],
        col_major[0][2] * v[0] + col_major[1][2] * v[1] + col_major[2][2] * v[2] + col_major[3][2] * v[3],
        col_major[0][3] * v[0] + col_major[1][3] * v[1] + col_major[2][3] * v[2] + col_major[3][3] * v[3],
    ]
}

/// Builds the column-major `4×4` matrix mapping `(dx, dy, dz, 1.0)` (pivot-relative DIPs) to
/// un-divided homogeneous clip coordinates, matching [`project_local_vertex_to_clip`] whenever
/// `w_clip >= STAGE_MIN_W_CLIP`. Constructed explicitly in row-major perspective order and
/// transposed to WGSL/HLSL column-major layout so `clip.w = 1.0 - z1 / d`.
pub fn build_group_projection_matrix_col_major(
    pose: GroupPose3D,
    view_w_dip: f32,
    view_h_dip: f32,
) -> [[f32; 4]; 4] {
    let vw = view_w_dip.max(1.0);
    let vh = view_h_dip.max(1.0);
    let inv_d = 1.0 / STAGE_PERSPECTIVE_D_DIP;
    let s = pose.group_scale;
    let (sin_y, cos_y) = pose.theta_y_rad.sin_cos();
    let px = pose.pivot[0];
    let py = pose.pivot[1];
    let tx = pose.group_tx;

    let w_dx = s * sin_y * inv_d;
    let w_dz = -s * cos_y * inv_d;
    let w_one = 1.0;

    let xh_dx = s * cos_y + px * w_dx;
    let xh_dz = s * sin_y + px * w_dz;
    let xh_one = px + tx;

    let yh_dx = py * w_dx;
    let yh_dy = s;
    let yh_dz = py * w_dz;
    let yh_one = py;

    let sx_ndc = 2.0 / vw;
    let sy_ndc = 2.0 / vh;

    let row_major = [
        [sx_ndc * xh_dx - w_dx, 0.0, sx_ndc * xh_dz - w_dz, sx_ndc * xh_one - w_one],
        [w_dx - sy_ndc * yh_dx, -sy_ndc * yh_dy, w_dz - sy_ndc * yh_dz, w_one - sy_ndc * yh_one],
        [0.5 * w_dx, 0.0, 0.5 * w_dz, 0.5 * w_one],
        [w_dx, 0.0, w_dz, w_one],
    ];
    transpose_4x4(row_major)
}
