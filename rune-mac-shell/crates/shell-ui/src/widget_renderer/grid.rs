use shell_widget_ir::WidgetSize;

use super::tokens::{
    STACK_MERGE_MIN_OVERLAP, WIDGET_ACCESSORY_STEP_DIP, WIDGET_COLLISION_GAP_DIP,
    WIDGET_GRID_ORIGIN_X_DIP, WIDGET_GRID_ORIGIN_Y_DIP, WIDGET_SLOT_STEP_DIP,
};

/// Axis-aligned card rectangle in logical desktop DIP coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardRectDip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl CardRectDip {
    /// Area of overlap divided by smaller card area (`0.0..=1.0`).
    pub fn overlap_ratio(self, other: Self) -> f32 {
        let ix0 = self.x.max(other.x);
        let iy0 = self.y.max(other.y);
        let ix1 = (self.x + self.w).min(other.x + other.w);
        let iy1 = (self.y + self.h).min(other.y + other.h);
        if ix1 <= ix0 || iy1 <= iy0 {
            return 0.0;
        }
        let inter = (ix1 - ix0) * (iy1 - iy0);
        let min_area = (self.w * self.h).min(other.w * other.h).max(1.0);
        inter / min_area
    }

    /// Returns `true` when this card overlaps `other` inside a `gap` safety halo.
    pub fn collides_with_gap(self, other: Self, gap: f32) -> bool {
        self.x < other.x + other.w + gap
            && self.x + self.w + gap > other.x
            && self.y < other.y + other.h + gap
            && self.y + self.h + gap > other.y
    }
}

/// Snaps a desktop card's raw top-left coordinates to the macOS `180 DIP` slot grid (or
/// `16 DIP` accessory grid) and clamps strictly inside `work_area = [wx, wy, ww, wh]`.
pub fn snap_card_to_grid(
    raw_x: f32,
    raw_y: f32,
    size: WidgetSize,
    work_area: [f32; 4],
) -> (f32, f32) {
    let (cw, ch) = size.dimensions_dip();
    let ox = work_area[0] + WIDGET_GRID_ORIGIN_X_DIP;
    let oy = work_area[1] + WIDGET_GRID_ORIGIN_Y_DIP;
    let step = if size.is_accessory() {
        WIDGET_ACCESSORY_STEP_DIP
    } else {
        WIDGET_SLOT_STEP_DIP
    };

    let gx = ((raw_x - ox) / step).round() * step + ox;
    let gy = ((raw_y - oy) / step).round() * step + oy;

    let min_x = work_area[0] + 8.0;
    let min_y = work_area[1] + 8.0;
    let max_x = (work_area[0] + work_area[2] - cw - 8.0).max(min_x);
    let max_y = (work_area[1] + work_area[3] - ch - 8.0).max(min_y);

    let max_grid_x = if max_x >= ox {
        ox + ((max_x - ox) / step).floor() * step
    } else {
        max_x
    };
    let max_grid_y = if max_y >= oy {
        oy + ((max_y - oy) / step).floor() * step
    } else {
        max_y
    };

    (gx.clamp(ox.min(max_x), max_grid_x), gy.clamp(oy.min(max_y), max_grid_y))
}

/// Keeps `resized_card_id` anchored within `work_area` (clamping onto the nearest in-bounds
/// grid slot when expanded near the right/bottom edge) and smoothly relocates any siblings
/// that now collide or extend past `work_area`.
pub fn reflow_cards_after_resize(
    cards: &mut [(u64, f32, f32, WidgetSize)],
    resized_card_id: u64,
    work_area: [f32; 4],
) {
    let Some(anchor_idx) = cards.iter().position(|(id, _, _, _)| *id == resized_card_id) else {
        return;
    };
    let anchor_sz = cards[anchor_idx].3;
    let (ax, ay) = snap_card_to_grid(cards[anchor_idx].1, cards[anchor_idx].2, anchor_sz, work_area);
    cards[anchor_idx].1 = ax;
    cards[anchor_idx].2 = ay;

    let (aw, ah) = anchor_sz.dimensions_dip();
    let mut placed = vec![CardRectDip {
        x: ax,
        y: ay,
        w: aw,
        h: ah,
    }];
    let mut settled = vec![false; cards.len()];
    settled[anchor_idx] = true;

    let min_x = work_area[0] + 8.0;
    let min_y = work_area[1] + 8.0;
    let max_right = work_area[0] + work_area[2] - 8.0;
    let max_bottom = work_area[1] + work_area[3] - 8.0;

    for (idx, (_, x, y, sz)) in cards.iter().enumerate() {
        if settled[idx] {
            continue;
        }
        let (w, h) = sz.dimensions_dip();
        let rect = CardRectDip { x: *x, y: *y, w, h };
        let in_bounds = rect.x >= min_x - 0.5
            && rect.y >= min_y - 0.5
            && rect.x + rect.w <= max_right + 0.5
            && rect.y + rect.h <= max_bottom + 0.5;
        let clean = in_bounds
            && !placed
                .iter()
                .any(|p| rect.collides_with_gap(*p, WIDGET_COLLISION_GAP_DIP));
        if clean {
            placed.push(rect);
            settled[idx] = true;
        }
    }

    let mut pending: Vec<usize> = (0..cards.len()).filter(|&i| !settled[i]).collect();
    pending.sort_by(|&a, &b| {
        cards[a]
            .2
            .total_cmp(&cards[b].2)
            .then_with(|| cards[a].1.total_cmp(&cards[b].1))
            .then_with(|| cards[a].0.cmp(&cards[b].0))
    });

    for idx in pending {
        let (_, x, y, sz) = cards[idx];
        let (nx, ny) = resolve_non_overlapping_position(x, y, sz, &placed, work_area);
        cards[idx].1 = nx;
        cards[idx].2 = ny;
        let (w, h) = sz.dimensions_dip();
        placed.push(CardRectDip { x: nx, y: ny, w, h });
    }
}

/// Finds the nearest collision-free grid slot for `(desired_x, desired_y, size)` inside `work_area`.
pub fn resolve_non_overlapping_position(
    desired_x: f32,
    desired_y: f32,
    size: WidgetSize,
    occupied: &[CardRectDip],
    work_area: [f32; 4],
) -> (f32, f32) {
    let (cw, ch) = size.dimensions_dip();
    let (sx, sy) = snap_card_to_grid(desired_x, desired_y, size, work_area);
    let candidate = CardRectDip {
        x: sx,
        y: sy,
        w: cw,
        h: ch,
    };
    if !occupied
        .iter()
        .any(|r| candidate.collides_with_gap(*r, WIDGET_COLLISION_GAP_DIP))
    {
        return (sx, sy);
    }

    let ox = work_area[0] + WIDGET_GRID_ORIGIN_X_DIP;
    let oy = work_area[1] + WIDGET_GRID_ORIGIN_Y_DIP;
    let cols = ((work_area[2] - 48.0) / WIDGET_SLOT_STEP_DIP).floor().max(1.0) as i32;
    let rows = ((work_area[3] - 64.0) / WIDGET_SLOT_STEP_DIP).floor().max(1.0) as i32;

    let mut best: Option<(f32, f32, f32)> = None;
    for r in 0..rows {
        for c in 0..cols {
            let cx = ox + (c as f32) * WIDGET_SLOT_STEP_DIP;
            let cy = oy + (r as f32) * WIDGET_SLOT_STEP_DIP;
            if cx + cw > work_area[0] + work_area[2] - 8.0
                || cy + ch > work_area[1] + work_area[3] - 8.0
            {
                continue;
            }
            let rect = CardRectDip {
                x: cx,
                y: cy,
                w: cw,
                h: ch,
            };
            if occupied
                .iter()
                .any(|o| rect.collides_with_gap(*o, WIDGET_COLLISION_GAP_DIP))
            {
                continue;
            }
            let dist_sq = (cx - sx) * (cx - sx) + (cy - sy) * (cy - sy);
            if best.is_none_or(|(_, _, b_dist)| dist_sq < b_dist) {
                best = Some((cx, cy, dist_sq));
            }
        }
    }
    best.map_or((sx, sy), |(x, y, _)| (x, y))
}

/// Computes exact horizontal center `dotCx = x + w + effectiveGap * 0.5` for a Smart Stack's
/// floating vertical dot indicator so dots sit centered inside the right neighbor gutter without
/// shifting or shrinking inner widget content (`bodyW` stays constant).
pub fn compute_stack_dot_center_x(
    card: CardRectDip,
    other_cards: &[CardRectDip],
    work_area_right: f32,
) -> f32 {
    let right_edge = card.x + card.w;
    let mut min_right_neighbor_x = work_area_right;
    for other in other_cards {
        let vert_overlap = other.y < card.y + card.h && other.y + other.h > card.y;
        if vert_overlap && other.x >= right_edge - 1.0 {
            min_right_neighbor_x = min_right_neighbor_x.min(other.x);
        }
    }
    let gap = (min_right_neighbor_x - right_edge).clamp(10.0, 22.0);
    let max_cx = work_area_right - 4.0;
    (right_edge + gap * 0.5).min(max_cx)
}

/// Identifies a merge target card/stack ID when dragging a same-size widget (`>= 38%` overlap).
pub fn find_merge_target_card(
    dragged_id: u64,
    dragged_rect: CardRectDip,
    dragged_size: WidgetSize,
    candidates: &[(u64, WidgetSize, CardRectDip)],
) -> Option<u64> {
    if dragged_size.is_accessory() {
        return None;
    }
    candidates
        .iter()
        .filter(|(id, size, _)| *id != dragged_id && *size == dragged_size)
        .filter_map(|(id, _, rect)| {
            let ratio = dragged_rect.overlap_ratio(*rect);
            (ratio >= STACK_MERGE_MIN_OVERLAP).then_some((*id, ratio))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflow_clamps_right_edge_small_to_medium_resize_inside_work_area() {
        let work_area = [0.0, 0.0, 560.0, 620.0];
        let mut cards = vec![
            (1, 24.0, 44.0, WidgetSize::Small),
            (2, 384.0, 44.0, WidgetSize::Small),
            (3, 384.0, 224.0, WidgetSize::Medium),
        ];
        reflow_cards_after_resize(&mut cards, 3, work_area);
        let (w3, _) = WidgetSize::Medium.dimensions_dip();
        assert_eq!(cards[2].1, 204.0, "right-edge expansion snaps cleanly left onto 180px grid");
        assert!(cards[2].1 + w3 <= work_area[2] - 8.0);
        assert_eq!(cards[0].1, 24.0, "non-colliding sibling keeps its position");
    }

    #[test]
    fn reflow_relocates_colliding_sibling_when_card_grows_medium_to_large() {
        let work_area = [0.0, 0.0, 920.0, 720.0];
        let mut cards = vec![
            (1, 24.0, 44.0, WidgetSize::Large),
            (2, 24.0, 224.0, WidgetSize::Medium),
            (3, 384.0, 44.0, WidgetSize::Small),
        ];
        reflow_cards_after_resize(&mut cards, 1, work_area);
        let r1 = CardRectDip { x: cards[0].1, y: cards[0].2, w: 344.0, h: 344.0 };
        let r2 = CardRectDip { x: cards[1].1, y: cards[1].2, w: 344.0, h: 164.0 };
        let r3 = CardRectDip { x: cards[2].1, y: cards[2].2, w: 164.0, h: 164.0 };
        assert!(!r1.collides_with_gap(r2, WIDGET_COLLISION_GAP_DIP));
        assert!(!r1.collides_with_gap(r3, WIDGET_COLLISION_GAP_DIP));
        assert!(!r2.collides_with_gap(r3, WIDGET_COLLISION_GAP_DIP));
        assert_eq!((cards[2].1, cards[2].2), (384.0, 44.0));
    }
}
