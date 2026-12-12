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

/// Horizontal bilateral `180 DIP` slot lattice anchored symmetrically at `24 DIP` from both left
/// and right edges of `work_area = [wx, wy, ww, wh]`.
#[derive(Clone, Copy, Debug)]
struct HorizontalGridLattice {
    work_left: f32,
    work_w: f32,
    work_right: f32,
    min_x: f32,
    ox_left: f32,
    max_left_unit_x: f32,
    right_origin_unit_x: f32,
    has_right_lattice: bool,
}

impl HorizontalGridLattice {
    fn new(work_area: [f32; 4]) -> Self {
        let work_left = work_area[0];
        let work_w = work_area[2];
        let work_right = work_left + work_w;
        let min_x = work_left + 8.0;
        let ox_left = work_left + WIDGET_GRID_ORIGIN_X_DIP;
        let unit_w = WidgetSize::Small.dimensions_dip().0;
        let max_unit_x = (work_right - unit_w - 8.0).max(min_x);
        let max_left_unit_x = if max_unit_x >= ox_left {
            ox_left + ((max_unit_x - ox_left) / WIDGET_SLOT_STEP_DIP).floor() * WIDGET_SLOT_STEP_DIP
        } else {
            max_unit_x
        };
        let right_origin_unit_x = work_right - WIDGET_GRID_ORIGIN_X_DIP - unit_w;
        let has_right_lattice = right_origin_unit_x > max_left_unit_x + 0.5;
        Self {
            work_left,
            work_w,
            work_right,
            min_x,
            ox_left,
            max_left_unit_x,
            right_origin_unit_x,
            has_right_lattice,
        }
    }

    fn snap_left(self, raw_x: f32, cw: f32) -> f32 {
        let step = WIDGET_SLOT_STEP_DIP;
        let max_x = (self.work_right - cw - 8.0).max(self.min_x);
        let max_grid_x = if max_x >= self.ox_left {
            self.ox_left + ((max_x - self.ox_left) / step).floor() * step
        } else {
            max_x
        };
        let gx = ((raw_x - self.ox_left) / step).round() * step + self.ox_left;
        gx.clamp(self.ox_left.min(max_x), max_grid_x)
    }

    fn snap_right(self, raw_x: f32, cw: f32) -> f32 {
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left {
            return self.snap_left(raw_x, cw);
        }
        let step = WIDGET_SLOT_STEP_DIP;
        let max_k = ((ox_right - self.ox_left) / step).floor().max(0.0);
        let k = ((ox_right - raw_x) / step).round().clamp(0.0, max_k);
        ox_right - k * step
    }

    fn is_aligned_left(self, x: f32) -> bool {
        let q = (x - self.ox_left) / WIDGET_SLOT_STEP_DIP;
        q >= -0.05 && ((q - q.round()).abs() * WIDGET_SLOT_STEP_DIP) <= 1.0
    }

    fn is_aligned_right_edge(self, right_edge: f32) -> bool {
        if !self.has_right_lattice {
            return false;
        }
        let dist = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - right_edge;
        let q = dist / WIDGET_SLOT_STEP_DIP;
        q >= -0.05 && ((q - q.round()).abs() * WIDGET_SLOT_STEP_DIP) <= 1.0
    }

    fn prefer_right(self, raw_x: f32, raw_y: f32, cw: f32, ch: f32, occupied: &[CardRectDip]) -> bool {
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left {
            return false;
        }
        let edge_band = WIDGET_SLOT_STEP_DIP * 0.5;
        if raw_x <= self.ox_left + edge_band {
            return false;
        }
        if raw_x + cw >= self.work_right - WIDGET_GRID_ORIGIN_X_DIP - edge_band {
            return true;
        }
        if !occupied.is_empty() {
            let reach = WIDGET_SLOT_STEP_DIP + 40.0;
            let mut any_left = false;
            let mut any_right = false;
            for o in occupied {
                let dx = (o.x - (raw_x + cw)).max(raw_x - (o.x + o.w)).max(0.0);
                let dy = (o.y - (raw_y + ch)).max(raw_y - (o.y + o.h)).max(0.0);
                if dx <= reach && dy <= reach {
                    any_left |= self.is_aligned_left(o.x);
                    any_right |= self.is_aligned_right_edge(o.x + o.w);
                }
            }
            if any_right && !any_left {
                return true;
            }
            if any_left && !any_right {
                return false;
            }
        }
        raw_x + cw * 0.5 > self.work_left + self.work_w * 0.5
    }

    fn candidate_columns(self, cw: f32, prefer_right: bool) -> Vec<(f32, bool)> {
        let step = WIDGET_SLOT_STEP_DIP;
        let max_right = self.work_right - 8.0;
        let mut left_cols = Vec::new();
        let mut c = 0;
        loop {
            let cx = self.ox_left + (c as f32) * step;
            if cx + cw > max_right + 0.5 && c > 0 {
                break;
            }
            if cx + cw <= max_right + 0.5 {
                left_cols.push((cx, !prefer_right));
            }
            c += 1;
            if c > 64 {
                break;
            }
        }

        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left {
            return left_cols;
        }

        let mut right_cols = Vec::new();
        let mut rc = 0;
        loop {
            let cx = ox_right - (rc as f32) * step;
            if cx < self.ox_left - 0.5 {
                break;
            }
            right_cols.push((cx, prefer_right));
            rc += 1;
            if rc > 64 {
                break;
            }
        }

        let mut out = if prefer_right { right_cols } else { left_cols };
        let secondary = if prefer_right {
            self.collect_unique_left_cols(cw, &out)
        } else {
            self.collect_unique_right_cols(cw, &out)
        };
        out.extend(secondary);
        out
    }

    fn collect_unique_left_cols(self, cw: f32, existing: &[(f32, bool)]) -> Vec<(f32, bool)> {
        let mut cols = Vec::new();
        let max_right = self.work_right - 8.0;
        for c in 0..64 {
            let cx = self.ox_left + (c as f32) * WIDGET_SLOT_STEP_DIP;
            if cx + cw > max_right + 0.5 {
                break;
            }
            if !existing.iter().any(|(ex, _)| (*ex - cx).abs() <= 1.0) {
                cols.push((cx, false));
            }
        }
        cols
    }

    fn collect_unique_right_cols(self, cw: f32, existing: &[(f32, bool)]) -> Vec<(f32, bool)> {
        let mut cols = Vec::new();
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        for rc in 0..64 {
            let cx = ox_right - (rc as f32) * WIDGET_SLOT_STEP_DIP;
            if cx < self.ox_left - 0.5 {
                break;
            }
            if !existing.iter().any(|(ex, _)| (*ex - cx).abs() <= 1.0) {
                cols.push((cx, false));
            }
        }
        cols
    }
}

fn snap_y_to_grid(raw_y: f32, ch: f32, step: f32, work_area: [f32; 4]) -> f32 {
    let oy = work_area[1] + WIDGET_GRID_ORIGIN_Y_DIP;
    let min_y = work_area[1] + 8.0;
    let max_y = (work_area[1] + work_area[3] - ch - 8.0).max(min_y);
    let max_grid_y = if max_y >= oy {
        oy + ((max_y - oy) / step).floor() * step
    } else {
        max_y
    };
    let gy = ((raw_y - oy) / step).round() * step + oy;
    gy.clamp(oy.min(max_y), max_grid_y)
}

/// Snaps a desktop card's raw top-left coordinates to the macOS `180 DIP` bilateral slot grid
/// (anchored symmetrically at `24 DIP` from the nearest horizontal screen half, or `16 DIP`
/// accessory grid) and clamps strictly inside `work_area = [wx, wy, ww, wh]`.
pub fn snap_card_to_grid(
    raw_x: f32,
    raw_y: f32,
    size: WidgetSize,
    work_area: [f32; 4],
) -> (f32, f32) {
    let (cw, ch) = size.dimensions_dip();
    if size.is_accessory() {
        let ox = work_area[0] + WIDGET_GRID_ORIGIN_X_DIP;
        let step = WIDGET_ACCESSORY_STEP_DIP;
        let min_x = work_area[0] + 8.0;
        let max_x = (work_area[0] + work_area[2] - cw - 8.0).max(min_x);
        let max_grid_x = if max_x >= ox {
            ox + ((max_x - ox) / step).floor() * step
        } else {
            max_x
        };
        let gx = (((raw_x - ox) / step).round() * step + ox).clamp(ox.min(max_x), max_grid_x);
        let gy = snap_y_to_grid(raw_y, ch, step, work_area);
        return (gx, gy);
    }

    let lattice = HorizontalGridLattice::new(work_area);
    let gx = if lattice.prefer_right(raw_x, raw_y, cw, ch, &[]) {
        lattice.snap_right(raw_x, cw)
    } else {
        lattice.snap_left(raw_x, cw)
    };
    let gy = snap_y_to_grid(raw_y, ch, WIDGET_SLOT_STEP_DIP, work_area);
    (gx, gy)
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

/// Reconciles persisted or live desktop widget cards against `work_area`:
/// - Optionally migrates legacy `schema_version < 4` right-half cards that were clamped at the old
///   left-origin grid ceiling onto the symmetric `24 DIP` right-origin lattice;
/// - Preserves right-edge alignment across live display/DPI width changes (`prev_work_area`);
/// - Rigidly pre-shifts horizontally overflowing right-side clusters to preserve column ordering,
///   then clamps any remaining out-of-bounds or colliding cards onto collision-free grid slots.
///
/// Returns `true` when any card coordinate changed by more than `0.5 DIP`.
pub fn reconcile_cards_to_work_area(
    cards: &mut [(u64, f32, f32, WidgetSize)],
    prev_work_area: Option<[f32; 4]>,
    work_area: [f32; 4],
    migrate_legacy_right_clamped: bool,
) -> bool {
    if cards.is_empty() {
        return false;
    }
    let before: Vec<(f32, f32)> = cards.iter().map(|c| (c.1, c.2)).collect();
    let lattice = HorizontalGridLattice::new(work_area);
    let work_center_x = lattice.work_left + lattice.work_w * 0.5;
    let unit_w = WidgetSize::Small.dimensions_dip().0;

    if migrate_legacy_right_clamped && lattice.has_right_lattice {
        let delta_x = lattice.right_origin_unit_x - lattice.max_left_unit_x;
        let legacy_ceiling_right = lattice.max_left_unit_x + unit_w;
        let has_ceiling_card = cards.iter().any(|(_, x, _, sz)| {
            let (w, _) = sz.dimensions_dip();
            !sz.is_accessory()
                && (*x + w * 0.5 > work_center_x)
                && ((*x + w) - legacy_ceiling_right).abs() <= 1.5
        });
        if has_ceiling_card && delta_x > 0.5 {
            for (_, x, _, sz) in cards.iter_mut() {
                let (w, _) = sz.dimensions_dip();
                if !sz.is_accessory()
                    && (*x + w * 0.5 > work_center_x)
                    && lattice.is_aligned_left(*x)
                    && !lattice.is_aligned_right_edge(*x + w)
                {
                    *x += delta_x;
                }
            }
        }
    }

    if let Some(prev) = prev_work_area
        && ((prev[2] - work_area[2]).abs() > 0.5 || (prev[0] - work_area[0]).abs() > 0.5)
    {
        let prev_lat = HorizontalGridLattice::new(prev);
        let prev_center = prev_lat.work_left + prev_lat.work_w * 0.5;
        for (_, x, _, sz) in cards.iter_mut() {
            if sz.is_accessory() {
                continue;
            }
            let (w, _) = sz.dimensions_dip();
            if (*x + w * 0.5 > prev_center) && prev_lat.is_aligned_right_edge(*x + w) {
                let right_offset = prev_lat.work_right - (*x + w);
                *x = (lattice.work_right - right_offset - w).max(lattice.min_x);
            }
        }
    }

    let max_card_right = cards
        .iter()
        .filter(|(_, _, _, sz)| !sz.is_accessory())
        .map(|(_, x, _, sz)| *x + sz.dimensions_dip().0)
        .fold(f32::NEG_INFINITY, f32::max);
    if max_card_right > lattice.work_right - 8.0 + 0.5 {
        let target_right =
            (lattice.work_right - WIDGET_GRID_ORIGIN_X_DIP).max(lattice.min_x + unit_w);
        let overflow = (max_card_right - target_right).max(0.0);
        if overflow > 0.5 {
            let floor_x = lattice.ox_left.min(lattice.min_x);
            for (_, x, _, sz) in cards.iter_mut() {
                if sz.is_accessory() {
                    continue;
                }
                let (w, _) = sz.dimensions_dip();
                if *x + w * 0.5 > work_center_x || *x + w > lattice.work_right - 8.0 {
                    *x = (*x - overflow).max(floor_x);
                }
            }
        }
    }

    clamp_and_reflow_cards_in_bounds(cards, work_area);

    cards
        .iter()
        .zip(before)
        .any(|((_, nx, ny, _), (ox, oy))| (*nx - ox).abs() > 0.5 || (*ny - oy).abs() > 0.5)
}

fn clamp_and_reflow_cards_in_bounds(cards: &mut [(u64, f32, f32, WidgetSize)], work_area: [f32; 4]) {
    let min_x = work_area[0] + 8.0;
    let min_y = work_area[1] + 8.0;
    let max_right = work_area[0] + work_area[2] - 8.0;
    let max_bottom = work_area[1] + work_area[3] - 8.0;

    let mut placed: Vec<CardRectDip> = Vec::with_capacity(cards.len());
    let mut settled = vec![false; cards.len()];

    for (idx, (_, x, y, sz)) in cards.iter().enumerate() {
        let (w, h) = sz.dimensions_dip();
        let rect = CardRectDip { x: *x, y: *y, w, h };
        let in_bounds = rect.x >= min_x - 0.5
            && rect.y >= min_y - 0.5
            && rect.x + rect.w <= max_right + 0.5
            && rect.y + rect.h <= max_bottom + 0.5;
        if in_bounds
            && !placed
                .iter()
                .any(|p| rect.collides_with_gap(*p, WIDGET_COLLISION_GAP_DIP))
        {
            placed.push(rect);
            settled[idx] = true;
        }
    }

    if settled.iter().all(|&s| s) {
        return;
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
    let (sx, sy) = if size.is_accessory() {
        snap_card_to_grid(desired_x, desired_y, size, work_area)
    } else {
        let lattice = HorizontalGridLattice::new(work_area);
        let gx = if lattice.prefer_right(desired_x, desired_y, cw, ch, occupied) {
            lattice.snap_right(desired_x, cw)
        } else {
            lattice.snap_left(desired_x, cw)
        };
        let gy = snap_y_to_grid(desired_y, ch, WIDGET_SLOT_STEP_DIP, work_area);
        (gx, gy)
    };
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

    let lattice = HorizontalGridLattice::new(work_area);
    let prefer_right =
        !size.is_accessory() && lattice.prefer_right(desired_x, desired_y, cw, ch, occupied);
    let cols = lattice.candidate_columns(cw, prefer_right);
    let oy = work_area[1] + WIDGET_GRID_ORIGIN_Y_DIP;
    let max_bottom = work_area[1] + work_area[3] - 8.0;
    let rows = ((work_area[3] - WIDGET_GRID_ORIGIN_Y_DIP - 8.0) / WIDGET_SLOT_STEP_DIP)
        .floor()
        .max(1.0) as i32
        + 1;

    let mut best: Option<(f32, f32, f32)> = None;
    for r in 0..rows {
        let cy = oy + (r as f32) * WIDGET_SLOT_STEP_DIP;
        if cy + ch > max_bottom + 0.5 {
            continue;
        }
        for &(cx, is_primary_lattice) in &cols {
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
            let lattice_penalty = if is_primary_lattice { 0.0 } else { 64.0 };
            let dist_sq = (cx - sx) * (cx - sx) + (cy - sy) * (cy - sy) + lattice_penalty;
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
