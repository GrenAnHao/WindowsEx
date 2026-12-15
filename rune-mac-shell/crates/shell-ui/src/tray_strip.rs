//! Pure right-anchored Dock-like dual-zone System Tray strip geometry
//! (`[ › ] [ Collapsible ] │ [ Pinned ]`), `4.0 DIP` click-vs-drag disambiguation,
//! slot-midpoint drag preview solver, and tooltip dwell/debounce state machine.

use std::collections::HashMap;

use crate::state::TrayClickEvent;
use crate::tokens::{
    MENUBAR_TRAY_CHEVRON_GAP_DIP, MENUBAR_TRAY_CHEVRON_W_DIP, MENUBAR_TRAY_DIVIDER_H_DIP,
    MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP, MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP,
    MENUBAR_TRAY_DIVIDER_W_DIP, MENUBAR_TRAY_DRAG_THRESHOLD_DIP,
    MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP, MENUBAR_TRAY_ITEM_GAP_DIP, MENUBAR_TRAY_ITEM_H_DIP,
    MENUBAR_TRAY_ITEM_W_DIP, MENUBAR_TRAY_MAX_SPACING_DIP, MENUBAR_TRAY_MIN_SPACING_DIP,
    MENUBAR_TRAY_TOOLTIP_DWELL_S, MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S,
    MENUBAR_TRAY_TOOLTIP_SWITCH_S,
};

/// Partition ownership of a System Tray icon across the vertical `│` divider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayZone {
    /// Left collapsible zone (hidden when collapsed, revealed left of `│` when expanded/dragging).
    Collapsible,
    /// Right pinned zone (always visible on the right of `│`).
    Pinned,
}

/// Recorded pointer-down state on a tray icon prior to the `4.0 DIP` drag disambiguation threshold.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingTrayPress {
    pub id: String,
    pub origin_zone: TrayZone,
    pub origin_index: usize,
    pub down_x_dip: f32,
    pub down_y_dip: f32,
    /// Anchored MenuBar-window DIP coordinate of `tray_right_edge` captured at pointer-down so
    /// right-edge-relative cursor projection stays invariant even while the strip expands leftward.
    pub tray_right_edge_dip: f32,
    pub icon_rect_dip: [f32; 4],
    pub clicks: u32,
}

/// Active tray icon drag-reorder / cross-divider transfer session (`|dx| >= 4.0 DIP`).
#[derive(Clone, Debug, PartialEq)]
pub struct TrayDragSession {
    pub id: String,
    pub origin_zone: TrayZone,
    pub origin_index: usize,
    pub target_zone: TrayZone,
    pub target_index: usize,
    pub down_x_dip: f32,
    pub down_y_dip: f32,
    /// Stationary right edge of the tray strip in MenuBar-window DIPs.
    pub tray_right_edge_dip: f32,
    /// Current pointer X in MenuBar-window DIPs.
    pub cursor_x_dip: f32,
    /// Current pointer Y in MenuBar-window DIPs.
    pub cursor_y_dip: f32,
    /// True when dragging a pinned icon from collapsed state temporarily auto-expanded the strip.
    pub auto_expanded_for_drag: bool,
    /// Non-dragged collapsible icon IDs (left -> right) snapshotted at drag activation.
    pub rest_collapsible_ids: Vec<String>,
    /// Non-dragged pinned icon IDs (left -> right) snapshotted at drag activation.
    pub rest_pinned_ids: Vec<String>,
}

/// Complete press/drag disambiguation phase for the MenuBar System Tray strip.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum TrayDragPhase {
    #[default]
    Idle,
    Pending(PendingTrayPress),
    Active(TrayDragSession),
}

/// Atomic committed result emitted on pointer-up when a tray drag changes order or zone ownership.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayReorderCommit {
    pub moved_id: String,
    pub from_zone: TrayZone,
    pub from_index: usize,
    pub to_zone: TrayZone,
    pub to_index: usize,
    /// `true` when the icon crossed `│` (`Collapsible <-> Pinned`), requiring registry `IsPromoted` sync.
    pub crossed_divider: bool,
    /// Final ordered collapsible icon IDs (left -> right).
    pub collapsible_ids: Vec<String>,
    /// Final ordered pinned icon IDs (left -> right).
    pub pinned_ids: Vec<String>,
    /// `false` when the strip was temporarily auto-expanded solely for this drag gesture.
    pub keep_expanded: bool,
}

/// Result returned when pointer release concludes a tray press or drag gesture.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayPointerUpOutcome {
    /// No tray press/drag was active.
    None,
    /// Pointer stayed within `< 4.0 DIP`: forward a real click/double-click using `icon_rect_dip`.
    Click {
        id: String,
        event: TrayClickEvent,
        icon_rect_dip: [f32; 4],
    },
    /// Active drag returned to its original slot & zone (no layout mutation needed).
    DragNoOp {
        id: String,
        restore_collapsed: bool,
    },
    /// Active drag changed icon order and/or crossed the `│` divider.
    DragCommitted(TrayReorderCommit),
}

/// Computed right-anchored layout rects (`[x, y, width, height]`) for the dual-zone MenuBar
/// System Tray strip (`[ › ] [ Collapsible ] │ [ Pinned ]`).
#[derive(Clone, Debug, PartialEq)]
pub struct TrayStripGeometry {
    pub tray_right_edge: f32,
    pub pinned_left_edge: f32,
    pub viewport_x: f32,
    pub viewport_w: f32,
    /// Right clip boundary of the collapsible sub-viewport (`pinned_left_edge - divider_slot_w`,
    /// clamped to `>= viewport_x`) so collapsible icons never bleed across the `│` divider.
    pub collapsible_clip_right: f32,
    /// Exact `1.0 × 14.0 DIP` vertical divider rect when visible (`viewport_w > 0`).
    pub divider: Option<[f32; 4]>,
    /// Full `9.0 DIP` horizontal divider slot rect (`4 + 1 + 4 DIP`) when visible.
    pub divider_slot: Option<[f32; 4]>,
    /// Guaranteed `22.0 DIP` empty drop-target rect on the left of `│` when collapsible has `0` items.
    pub empty_collapsible_zone: Option<[f32; 4]>,
    /// Guaranteed `22.0 DIP` empty drop-target rect on the right of `│` when pinned has `0` items.
    pub empty_pinned_zone: Option<[f32; 4]>,
    pub chevron: Option<[f32; 4]>,
    pub pinned: Vec<[f32; 4]>,
    pub overflow: Vec<[f32; 4]>,
    pub left_edge: f32,
}

impl TrayStripGeometry {
    /// Total logical width of the tray strip from `left_edge` to `tray_right_edge`.
    #[inline]
    pub fn total_w(&self) -> f32 {
        (self.tray_right_edge - self.left_edge).max(0.0)
    }

    /// Intersects each unclipped collapsible item rect with `[viewport_x, collapsible_clip_right] × [0, H]`,
    /// returning `None` for items completely outside the active clip viewport.
    pub fn clipped_overflow(&self) -> Vec<Option<[f32; 4]>> {
        let clip_left = self.viewport_x;
        let clip_right = self.collapsible_clip_right;
        self.overflow
            .iter()
            .map(|&r| {
                let x0 = r[0].max(clip_left);
                let x1 = (r[0] + r[2]).min(clip_right);
                if x1 <= x0 {
                    None
                } else {
                    Some([x0, r[1], x1 - x0, r[3]])
                }
            })
            .collect()
    }
}

/// Preview geometry computed during an active [`TrayDragSession`] in the same coordinate space
/// as `tray_right_edge` (typically `0.0` right-edge-relative DIPs).
#[derive(Clone, Debug, PartialEq)]
pub struct TrayDragPreviewLayout {
    pub geometry: TrayStripGeometry,
    /// Target left-edge X coordinate for every non-dragged icon ID.
    pub item_target_x: HashMap<String, f32>,
    /// Target left-edge X coordinate for the `1px` vertical `│` divider line.
    pub divider_target_x: Option<f32>,
    /// Clamped horizontal center X for the lifted dragged icon.
    pub drag_center_x: f32,
}

/// Returns `true` when horizontal pointer travel from `down_x_dip` to `cursor_x_dip` crosses the
/// `4.0 DIP` click-vs-drag disambiguation threshold (`>= MENUBAR_TRAY_DRAG_THRESHOLD_DIP`).
#[inline]
pub fn should_activate_tray_drag(down_x_dip: f32, cursor_x_dip: f32) -> bool {
    down_x_dip.is_finite()
        && cursor_x_dip.is_finite()
        && (cursor_x_dip - down_x_dip).abs() >= MENUBAR_TRAY_DRAG_THRESHOLD_DIP
}

#[inline]
fn clamp_tray_item_gap_dip(item_gap_dip: f32) -> f32 {
    if item_gap_dip.is_finite() {
        item_gap_dip.clamp(MENUBAR_TRAY_MIN_SPACING_DIP, MENUBAR_TRAY_MAX_SPACING_DIP)
    } else {
        MENUBAR_TRAY_ITEM_GAP_DIP
    }
}

/// Computes right-anchored dual-zone System Tray strip geometry (`[ › ] [ LeftZone ] │ [ Pinned ]`)
/// with explicit control over empty drop-target reservation:
/// - `allow_empty_drop_zones == true`: normal expanded / drag layout — reserves a `22.0 DIP`
///   empty drop-target zone on whichever side of `│` has `0` items while expanded or dragging.
/// - `allow_empty_drop_zones == false`: collapsed Auto-Peek projection — temporarily reveals
///   blinking `Collapsible` icons left of `│` with zero horizontal drift on `Pinned` and no
///   empty drop-target boxes.
#[allow(clippy::too_many_arguments)]
pub fn compute_dual_zone_tray_geometry_ex(
    tray_right_edge: f32,
    pinned_count: usize,
    collapsible_count: usize,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
    dragging: bool,
    allow_empty_drop_zones: bool,
) -> TrayStripGeometry {
    compute_dual_zone_tray_geometry_ex_with_gap(
        tray_right_edge,
        pinned_count,
        collapsible_count,
        has_chevron,
        progress,
        px_scale,
        dragging,
        allow_empty_drop_zones,
        MENUBAR_TRAY_ITEM_GAP_DIP,
    )
}

/// Explicit-spacing variant of [`compute_dual_zone_tray_geometry_ex`] with `item_gap_dip`
/// clamped to `[MENUBAR_TRAY_MIN_SPACING_DIP, MENUBAR_TRAY_MAX_SPACING_DIP]`.
#[allow(clippy::too_many_arguments)]
pub fn compute_dual_zone_tray_geometry_ex_with_gap(
    tray_right_edge: f32,
    pinned_count: usize,
    collapsible_count: usize,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
    dragging: bool,
    allow_empty_drop_zones: bool,
    item_gap_dip: f32,
) -> TrayStripGeometry {
    let w = MENUBAR_TRAY_ITEM_W_DIP;
    let h = MENUBAR_TRAY_ITEM_H_DIP;
    let gap = clamp_tray_item_gap_dip(item_gap_dip);
    let pitch = w + gap;
    let empty_w = MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP;
    let div_w = MENUBAR_TRAY_DIVIDER_W_DIP;
    let div_h = MENUBAR_TRAY_DIVIDER_H_DIP;
    let div_margin = MENUBAR_TRAY_DIVIDER_SIDE_MARGIN_DIP;
    let div_slot_w = MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP;

    let raw_p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let p = if dragging && raw_p <= 0.0 { 1.0 } else { raw_p };
    let expanded_or_dragging = dragging || p > 0.0;
    let reserve_empty = allow_empty_drop_zones && expanded_or_dragging;

    let mut pinned = Vec::with_capacity(pinned_count);
    for i in 0..pinned_count {
        let x = tray_right_edge
            - ((pinned_count - i) as f32) * w
            - ((pinned_count - 1 - i) as f32) * gap;
        pinned.push([x, 0.0, w, h]);
    }

    let (pinned_left_edge, empty_pinned_zone) = if pinned_count > 0 {
        let left = tray_right_edge
            - (pinned_count as f32) * w
            - ((pinned_count - 1) as f32) * gap;
        (left, None)
    } else if reserve_empty {
        let mut ep_w = empty_w * p;
        if px_scale.is_finite() && px_scale > 0.0 {
            ep_w = ((ep_w * px_scale).round() / px_scale).min(empty_w);
        }
        let left = tray_right_edge - ep_w;
        let zone = (ep_w > 0.0).then_some([left, 0.0, ep_w, h]);
        (left, zone)
    } else {
        (tray_right_edge, None)
    };

    let has_empty_collapsible = collapsible_count == 0 && reserve_empty;
    let collapsible_full_w = if collapsible_count > 0 {
        (collapsible_count as f32) * w + ((collapsible_count - 1) as f32) * gap
    } else if has_empty_collapsible {
        empty_w
    } else {
        0.0
    };
    let show_divider = collapsible_count > 0 || has_empty_collapsible || empty_pinned_zone.is_some();
    let divider_full_w = if show_divider { div_slot_w } else { 0.0 };
    let full_left_w = collapsible_full_w + divider_full_w;

    let mut viewport_w = full_left_w * p;
    if px_scale.is_finite() && px_scale > 0.0 {
        viewport_w = ((viewport_w * px_scale).round() / px_scale).min(full_left_w);
    }
    let viewport_x = pinned_left_edge - viewport_w;

    let (divider, divider_slot, collapsible_clip_right) = if show_divider && viewport_w > 0.0 {
        let slot_x = pinned_left_edge - div_slot_w;
        let line_x = slot_x + div_margin;
        let line_y = (h - div_h) * 0.5;
        let clip_r = slot_x.max(viewport_x);
        let div_rect = (line_x + div_w > viewport_x).then_some([line_x, line_y, div_w, div_h]);
        (div_rect, Some([slot_x, 0.0, div_slot_w, h]), clip_r)
    } else {
        (None, None, pinned_left_edge)
    };

    let mut overflow = Vec::with_capacity(collapsible_count);
    for j in 0..collapsible_count {
        overflow.push([viewport_x + (j as f32) * pitch, 0.0, w, h]);
    }

    let empty_collapsible_zone = if has_empty_collapsible && viewport_w > 0.0 {
        let x0 = viewport_x;
        let x1 = (viewport_x + empty_w).min(collapsible_clip_right);
        (x1 > x0).then_some([x0, 0.0, x1 - x0, h])
    } else {
        None
    };

    let (chevron, left_edge) = if has_chevron {
        let cx = viewport_x - MENUBAR_TRAY_CHEVRON_GAP_DIP - MENUBAR_TRAY_CHEVRON_W_DIP;
        (Some([cx, 0.0, MENUBAR_TRAY_CHEVRON_W_DIP, h]), cx)
    } else {
        (None, viewport_x)
    };

    TrayStripGeometry {
        tray_right_edge,
        pinned_left_edge,
        viewport_x,
        viewport_w,
        collapsible_clip_right,
        divider,
        divider_slot,
        empty_collapsible_zone,
        empty_pinned_zone,
        chevron,
        pinned,
        overflow,
        left_edge,
    }
}

/// Computes right-anchored dual-zone System Tray strip geometry (`[ › ] [ Collapsible ] │ [ Pinned ]`):
/// - Collapsed (`progress == 0.0 && !dragging`): hides collapsible items and `│` divider with
///   zero extra width and pins `pinned[0..N]` flush against `tray_right_edge`.
/// - Expanded (`progress > 0.0`) or dragging (`dragging == true`): expands `[ Collapsible ] │`
///   smoothly leftward from `pinned_left_edge` with zero horizontal displacement on `pinned[0..N]`,
///   and reserves a `22.0 DIP` drop-target zone on whichever side of `│` has `0` items.
pub fn compute_dual_zone_tray_geometry(
    tray_right_edge: f32,
    pinned_count: usize,
    collapsible_count: usize,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
    dragging: bool,
) -> TrayStripGeometry {
    compute_dual_zone_tray_geometry_with_gap(
        tray_right_edge,
        pinned_count,
        collapsible_count,
        has_chevron,
        progress,
        px_scale,
        dragging,
        MENUBAR_TRAY_ITEM_GAP_DIP,
    )
}

/// Explicit-spacing variant of [`compute_dual_zone_tray_geometry`].
#[allow(clippy::too_many_arguments)]
pub fn compute_dual_zone_tray_geometry_with_gap(
    tray_right_edge: f32,
    pinned_count: usize,
    collapsible_count: usize,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
    dragging: bool,
    item_gap_dip: f32,
) -> TrayStripGeometry {
    compute_dual_zone_tray_geometry_ex_with_gap(
        tray_right_edge,
        pinned_count,
        collapsible_count,
        has_chevron,
        progress,
        px_scale,
        dragging,
        true,
        item_gap_dip,
    )
}

/// Backward-compatible wrapper around [`compute_dual_zone_tray_geometry`] for non-dragging layouts.
pub fn compute_tray_strip_geometry(
    tray_right_edge: f32,
    pinned_count: usize,
    overflow_count: usize,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
) -> TrayStripGeometry {
    compute_dual_zone_tray_geometry(
        tray_right_edge,
        pinned_count,
        overflow_count,
        has_chevron,
        progress,
        px_scale,
        false,
    )
}

/// Evaluates the destination `(TrayZone, slot_index)` for a dragged tray icon given `cursor_x` in
/// the same coordinate space as `tray_right_edge`.
///
/// Cross-divider switching uses the exact pair of layout divider centers (`div_cx_if_pinned <
/// div_cx_if_collapsible`), guaranteeing natural single-slot hysteresis with zero boundary flicker,
/// including transitions into/out of `0`-item zones (`22.0 DIP` empty drop target).
pub fn compute_tray_drag_target(
    tray_right_edge: f32,
    rest_collapsible_len: usize,
    rest_pinned_len: usize,
    current_zone: TrayZone,
    current_index: usize,
    cursor_x: f32,
) -> (TrayZone, usize) {
    compute_tray_drag_target_with_gap(
        tray_right_edge,
        rest_collapsible_len,
        rest_pinned_len,
        current_zone,
        current_index,
        cursor_x,
        MENUBAR_TRAY_ITEM_GAP_DIP,
    )
}

/// Explicit-spacing variant of [`compute_tray_drag_target`].
pub fn compute_tray_drag_target_with_gap(
    tray_right_edge: f32,
    rest_collapsible_len: usize,
    rest_pinned_len: usize,
    current_zone: TrayZone,
    current_index: usize,
    cursor_x: f32,
    item_gap_dip: f32,
) -> (TrayZone, usize) {
    let w = MENUBAR_TRAY_ITEM_W_DIP;
    let gap = clamp_tray_item_gap_dip(item_gap_dip);
    let pitch = w + gap;
    let div_slot = MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP;
    let empty_w = MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP;

    let pinned_w_if_pinned =
        ((rest_pinned_len + 1) as f32) * w + (rest_pinned_len as f32) * gap;
    let div_cx_if_pinned = tray_right_edge - pinned_w_if_pinned - div_slot * 0.5;

    let pinned_w_if_collapsible = if rest_pinned_len == 0 {
        empty_w
    } else {
        (rest_pinned_len as f32) * w + ((rest_pinned_len - 1) as f32) * gap
    };
    let div_cx_if_collapsible = tray_right_edge - pinned_w_if_collapsible - div_slot * 0.5;

    let target_zone = match current_zone {
        TrayZone::Pinned => {
            if cursor_x < div_cx_if_pinned {
                TrayZone::Collapsible
            } else {
                TrayZone::Pinned
            }
        }
        TrayZone::Collapsible => {
            if cursor_x > div_cx_if_collapsible {
                TrayZone::Pinned
            } else {
                TrayZone::Collapsible
            }
        }
    };

    let (zone_left, max_idx) = match target_zone {
        TrayZone::Pinned => (tray_right_edge - pinned_w_if_pinned, rest_pinned_len),
        TrayZone::Collapsible => {
            let zone_right = tray_right_edge - pinned_w_if_collapsible - div_slot;
            let coll_w =
                ((rest_collapsible_len + 1) as f32) * w + (rest_collapsible_len as f32) * gap;
            (zone_right - coll_w, rest_collapsible_len)
        }
    };

    let raw_idx = (((cursor_x - zone_left) / pitch).floor() as isize)
        .clamp(0, max_idx as isize) as usize;
    let target_index = if target_zone == current_zone && max_idx > 0 {
        let mut idx = current_index.min(max_idx);
        let hysteresis = 1.0_f32;
        while idx < max_idx {
            let boundary = zone_left + ((idx + 1) as f32) * pitch - gap * 0.5;
            if cursor_x >= boundary + hysteresis {
                idx += 1;
            } else {
                break;
            }
        }
        while idx > 0 {
            let boundary = zone_left + (idx as f32) * pitch - gap * 0.5;
            if cursor_x <= boundary - hysteresis {
                idx -= 1;
            } else {
                break;
            }
        }
        idx
    } else {
        raw_idx
    };

    (target_zone, target_index)
}

/// Computes the complete live drag preview layout (including `22.0 DIP` empty drop zones, sibling
/// slot targets leaving a gap at `(target_zone, target_index)`, divider target X, and clamped
/// floating icon center X) in the coordinate space anchored at `tray_right_edge`.
pub fn compute_tray_drag_preview_layout(
    tray_right_edge: f32,
    session: &TrayDragSession,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
) -> TrayDragPreviewLayout {
    compute_tray_drag_preview_layout_with_gap(
        tray_right_edge,
        session,
        has_chevron,
        progress,
        px_scale,
        MENUBAR_TRAY_ITEM_GAP_DIP,
    )
}

/// Explicit-spacing variant of [`compute_tray_drag_preview_layout`].
pub fn compute_tray_drag_preview_layout_with_gap(
    tray_right_edge: f32,
    session: &TrayDragSession,
    has_chevron: bool,
    progress: f32,
    px_scale: f32,
    item_gap_dip: f32,
) -> TrayDragPreviewLayout {
    let preview_collapsible_count =
        session.rest_collapsible_ids.len() + usize::from(session.target_zone == TrayZone::Collapsible);
    let preview_pinned_count =
        session.rest_pinned_ids.len() + usize::from(session.target_zone == TrayZone::Pinned);

    let full_geom = compute_dual_zone_tray_geometry_with_gap(
        tray_right_edge,
        preview_pinned_count,
        preview_collapsible_count,
        has_chevron,
        1.0,
        px_scale,
        true,
        item_gap_dip,
    );
    let geometry = if (progress - 1.0).abs() <= 1e-4 {
        full_geom.clone()
    } else {
        compute_dual_zone_tray_geometry_with_gap(
            tray_right_edge,
            preview_pinned_count,
            preview_collapsible_count,
            has_chevron,
            progress,
            px_scale,
            false,
            item_gap_dip,
        )
    };

    let mut item_target_x =
        HashMap::with_capacity(session.rest_collapsible_ids.len() + session.rest_pinned_ids.len());
    for (k, id) in session.rest_collapsible_ids.iter().enumerate() {
        let slot = if session.target_zone == TrayZone::Collapsible && k >= session.target_index {
            k + 1
        } else {
            k
        };
        if let Some(r) = full_geom.overflow.get(slot) {
            item_target_x.insert(id.clone(), r[0]);
        }
    }
    for (k, id) in session.rest_pinned_ids.iter().enumerate() {
        let slot = if session.target_zone == TrayZone::Pinned && k >= session.target_index {
            k + 1
        } else {
            k
        };
        if let Some(r) = full_geom.pinned.get(slot) {
            item_target_x.insert(id.clone(), r[0]);
        }
    }

    let divider_target_x = full_geom.divider.map(|d| d[0]);
    let cursor_in_space = tray_right_edge + (session.cursor_x_dip - session.tray_right_edge_dip);
    let min_cx = full_geom.viewport_x + MENUBAR_TRAY_ITEM_W_DIP * 0.5;
    let max_cx = tray_right_edge - MENUBAR_TRAY_ITEM_W_DIP * 0.5;
    let drag_center_x = if max_cx >= min_cx {
        cursor_in_space.clamp(min_cx, max_cx)
    } else {
        cursor_in_space
    };

    TrayDragPreviewLayout {
        geometry,
        item_target_x,
        divider_target_x,
        drag_center_x,
    }
}

/// Builds the committed [`TrayReorderCommit`] for a finished [`TrayDragSession`], or returns
/// `None` when the icon was dropped back at its exact starting zone and slot index.
pub fn build_tray_reorder_commit(session: &TrayDragSession) -> Option<TrayReorderCommit> {
    if session.origin_zone == session.target_zone && session.origin_index == session.target_index {
        return None;
    }

    let mut collapsible_ids = session.rest_collapsible_ids.clone();
    let mut pinned_ids = session.rest_pinned_ids.clone();
    match session.target_zone {
        TrayZone::Collapsible => {
            let idx = session.target_index.min(collapsible_ids.len());
            collapsible_ids.insert(idx, session.id.clone());
        }
        TrayZone::Pinned => {
            let idx = session.target_index.min(pinned_ids.len());
            pinned_ids.insert(idx, session.id.clone());
        }
    }

    Some(TrayReorderCommit {
        moved_id: session.id.clone(),
        from_zone: session.origin_zone,
        from_index: session.origin_index,
        to_zone: session.target_zone,
        to_index: session.target_index,
        crossed_divider: session.origin_zone != session.target_zone,
        collapsible_ids,
        pinned_ids,
        keep_expanded: !session.auto_expanded_for_drag,
    })
}

/// Command emitted by [`TrayTooltipFsm`] to show, hide, or `0 ms` hard-hide the tray tooltip bubble.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayTooltipCommand {
    /// Show the built-in text tooltip bubble for tray icon `id`.
    Show { id: String },
    /// Normal dismissal when leaving the tray strip zone or entering tray strip animation suppression.
    Hide,
    /// Immediate `0 ms` hard-hide (no close fade-out) on cross-icon slide, external popup preemption,
    /// or mouse button press.
    HardHide,
}

/// Hover dwell / adjacent-switch / preemption state machine for System Tray tooltips.
#[derive(Clone, Debug, Default)]
pub struct TrayTooltipFsm {
    hovered: Option<String>,
    hover_entered_at: f64,
    pending_delay_s: Option<f64>,
    shown: Option<String>,
    /// Global suppression during tray expand/collapse animation or drag-reorder.
    suppressed: bool,
    /// Per-hover-cycle lock set on external custom flyout preemption or mouse button down;
    /// `tick()` will never emit `Show` while `true` until entering a new icon or leaving the zone.
    suppressed_for_current_hover: bool,
    /// Tracks whether the pointer has already hovered a tray icon during this tray-strip visit
    /// (cleared by `leave_zone`) so cross-icon sliding uses `MENUBAR_TRAY_TOOLTIP_SWITCH_S` (`480ms`)
    /// rather than cold entry `MENUBAR_TRAY_TOOLTIP_DWELL_S` (`550ms`).
    in_tray_strip_hover: bool,
    /// Most recently entered tray icon id during the current tray-strip visit.
    last_entered_id: Option<String>,
    /// Whether the currently hovered icon is flagged as a known custom hover flyout (`750ms`).
    hovered_is_known_custom_flyout: bool,
}

impl TrayTooltipFsm {
    /// Currently hovered tray icon id, if any.
    #[inline]
    pub fn hovered(&self) -> Option<&str> {
        self.hovered.as_deref()
    }

    /// Tray icon id whose tooltip is currently shown, if any.
    #[inline]
    pub fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    /// Alias of [`Self::shown`]: tray icon id whose built-in tooltip is currently visible.
    #[inline]
    pub fn shown_id(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    /// Whether a tray tooltip bubble is currently visible.
    #[inline]
    pub fn tooltip_visible(&self) -> bool {
        self.shown.is_some()
    }

    /// Whether the current hover cycle is locked out (preempted by a custom flyout or mouse down).
    #[inline]
    pub fn is_suppressed_for_current_hover(&self) -> bool {
        self.suppressed_for_current_hover
    }

    /// Records pointer entry into `id` at logical clock `now` (seconds) with custom-flyout profile:
    /// - If switching from another icon whose tooltip is currently visible, immediately clears
    ///   `shown` and returns `Some(TrayTooltipCommand::HardHide)` (no `0ms`/`50ms` instant scrub).
    /// - Resets `suppressed_for_current_hover = false`.
    /// - Arms delay: `750ms` if `is_known_custom_flyout`, else `480ms` for adjacent cross-icon
    ///   sliding, else `550ms` for cold entry.
    pub fn enter_with_profile(
        &mut self,
        id: &str,
        now: f64,
        is_known_custom_flyout: bool,
    ) -> Option<TrayTooltipCommand> {
        if self.hovered.as_deref() == Some(id) {
            return None;
        }

        // Re-entering the exact same icon whose tooltip is already visible (e.g. after brushing
        // across a 1 DIP inter-icon gap) keeps its tooltip open without flicker.
        if self.shown.as_deref() == Some(id) {
            self.hovered = Some(id.to_string());
            self.pending_delay_s = None;
            self.suppressed_for_current_hover = false;
            self.in_tray_strip_hover = true;
            self.last_entered_id = Some(id.to_string());
            self.hovered_is_known_custom_flyout = is_known_custom_flyout;
            return None;
        }

        let hard_hide = self.shown.take().map(|_| TrayTooltipCommand::HardHide);
        let is_adjacent_switch = self.in_tray_strip_hover
            && self
                .last_entered_id
                .as_deref()
                .is_some_and(|prev| prev != id);

        let delay = if is_known_custom_flyout {
            MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S
        } else if is_adjacent_switch {
            MENUBAR_TRAY_TOOLTIP_SWITCH_S
        } else {
            MENUBAR_TRAY_TOOLTIP_DWELL_S
        };

        self.hovered = Some(id.to_string());
        self.hover_entered_at = now;
        self.pending_delay_s = Some(delay);
        self.suppressed_for_current_hover = false;
        self.in_tray_strip_hover = true;
        self.last_entered_id = Some(id.to_string());
        self.hovered_is_known_custom_flyout = is_known_custom_flyout;

        hard_hide
    }

    /// Records pointer entry into `id` at logical clock `now` (seconds), delegating to
    /// [`Self::enter_with_profile`] with `is_known_custom_flyout = false`.
    pub fn enter(&mut self, id: &str, now: f64) -> Option<TrayTooltipCommand> {
        self.enter_with_profile(id, now, false)
    }

    /// Clears `hovered` and any pending dwell timer if `hovered` still points to `id`, keeping
    /// tray-strip visit state and any visible tooltip intact across `1 DIP` inter-icon gaps.
    pub fn leave_icon(&mut self, id: &str) {
        if self.hovered.as_deref() == Some(id) {
            self.hovered = None;
            self.pending_delay_s = None;
        }
    }

    /// Clears hover, adjacent-slide, and per-hover suppression state, and immediately hides any
    /// visible tooltip when the pointer exits the tray icon zone.
    pub fn leave_zone(&mut self) -> Option<TrayTooltipCommand> {
        self.hovered = None;
        self.pending_delay_s = None;
        self.suppressed_for_current_hover = false;
        self.in_tray_strip_hover = false;
        self.last_entered_id = None;
        self.hovered_is_known_custom_flyout = false;
        self.shown.take().map(|_| TrayTooltipCommand::Hide)
    }

    /// Preempts and locks out the built-in tooltip for the remainder of the current hover cycle,
    /// cancelling any pending timer and returning `Some(TrayTooltipCommand::HardHide)` if shown.
    pub fn suppress_current_hover(&mut self) -> Option<TrayTooltipCommand> {
        self.suppressed_for_current_hover = true;
        self.pending_delay_s = None;
        self.shown.take().map(|_| TrayTooltipCommand::HardHide)
    }

    /// Handles a mouse button press (left/right/middle) during hover: cancels pending tooltip,
    /// locks out the current hover cycle, and hard-hides any visible tooltip immediately.
    pub fn on_mouse_button_down(&mut self) -> Option<TrayTooltipCommand> {
        self.suppress_current_hover()
    }

    /// Suppresses tooltips while the tray expand/collapse animation or drag is active, hiding any
    /// open tooltip immediately and restarting dwell timing when suppression lifts.
    pub fn set_suppressed(&mut self, on: bool, now: f64) -> Option<TrayTooltipCommand> {
        if on {
            self.suppressed = true;
            self.hover_entered_at = now;
            self.shown.take().map(|_| TrayTooltipCommand::Hide)
        } else {
            if self.suppressed {
                self.suppressed = false;
                self.hover_entered_at = now;
                if self.hovered.is_some()
                    && self.shown.is_none()
                    && !self.suppressed_for_current_hover
                    && self.pending_delay_s.is_none()
                {
                    let delay = if self.hovered_is_known_custom_flyout {
                        MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S
                    } else {
                        MENUBAR_TRAY_TOOLTIP_DWELL_S
                    };
                    self.pending_delay_s = Some(delay);
                }
            }
            None
        }
    }

    /// Evaluates cold dwell (`550ms`), adjacent-switch (`480ms`), or known-flyout (`750ms`)
    /// timers at logical clock `now`. Never emits `Show` while `suppressed_for_current_hover` is set.
    pub fn tick(&mut self, now: f64) -> Option<TrayTooltipCommand> {
        if self.suppressed || self.suppressed_for_current_hover {
            return None;
        }
        let h = self.hovered.as_ref()?;
        if self.shown.as_deref() == Some(h.as_str()) {
            return None;
        }
        let delay = self.pending_delay_s?;
        if now - self.hover_entered_at >= delay - 1e-9 {
            self.pending_delay_s = None;
            self.shown = Some(h.clone());
            Some(TrayTooltipCommand::Show { id: h.clone() })
        } else {
            None
        }
    }

    /// Next logical clock deadline (seconds) at which `tick` can transition to `Show`.
    pub fn next_deadline(&self) -> Option<f64> {
        if self.suppressed || self.suppressed_for_current_hover {
            return None;
        }
        let h = self.hovered.as_ref()?;
        if self.shown.as_deref() == Some(h.as_str()) {
            return None;
        }
        let delay = self.pending_delay_s?;
        Some(self.hover_entered_at + delay)
    }
}

#[cfg(test)]
mod tests;
