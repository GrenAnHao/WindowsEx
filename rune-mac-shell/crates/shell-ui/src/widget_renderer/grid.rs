use shell_widget_ir::WidgetSize;

use super::tokens::{
    STACK_MERGE_MIN_OVERLAP, WIDGET_ACCESSORY_STEP_DIP, WIDGET_COLLISION_GAP_DIP,
    WIDGET_GRID_ORIGIN_X_DIP, WIDGET_GRID_ORIGIN_Y_DIP, WIDGET_SLOT_STEP_DIP,
};

/// Axis-aligned card rectangle in logical desktop DIP coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardRectDip { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl CardRectDip {
    /// Area of overlap divided by smaller card area (`0.0..=1.0`).
    pub fn overlap_ratio(self, other: Self) -> f32 {
        let (ix0, iy0) = (self.x.max(other.x), self.y.max(other.y));
        let (ix1, iy1) = ((self.x + self.w).min(other.x + other.w), (self.y + self.h).min(other.y + other.h));
        if ix1 <= ix0 || iy1 <= iy0 { return 0.0; }
        (ix1 - ix0) * (iy1 - iy0) / (self.w * self.h).min(other.w * other.h).max(1.0)
    }

    /// Returns `true` when this card overlaps `other` inside a `gap` safety halo.
    pub fn collides_with_gap(self, other: Self, gap: f32) -> bool {
        self.x < other.x + other.w + gap && self.x + self.w + gap > other.x
            && self.y < other.y + other.h + gap && self.y + self.h + gap > other.y
    }
}

fn snap_axis(raw: f32, extent: f32, start: f32, len: f32, inset: f32, step: f32) -> f32 {
    let (ox, min_v) = (start + inset, start + 8.0);
    let max_v = (start + len - extent - 8.0).max(min_v);
    let max_grid = if max_v >= ox { ox + ((max_v - ox) / step).floor() * step } else { max_v };
    (((raw - ox) / step).round() * step + ox).clamp(ox.min(max_v), max_grid)
}

#[derive(Clone, Copy, Debug)]
struct HorizontalGridLattice {
    work_left: f32, work_w: f32, work_right: f32, min_x: f32, ox_left: f32,
    max_left_unit_x: f32, right_origin_unit_x: f32, has_right_lattice: bool,
}

impl HorizontalGridLattice {
    fn new([work_left, _, work_w, _]: [f32; 4]) -> Self {
        let (work_right, min_x, ox_left) = (work_left + work_w, work_left + 8.0, work_left + WIDGET_GRID_ORIGIN_X_DIP);
        let unit_w = WidgetSize::Small.dimensions_dip().0;
        let max_unit_x = (work_right - unit_w - 8.0).max(min_x);
        let max_left_unit_x = if max_unit_x >= ox_left {
            ox_left + ((max_unit_x - ox_left) / WIDGET_SLOT_STEP_DIP).floor() * WIDGET_SLOT_STEP_DIP
        } else { max_unit_x };
        let right_origin_unit_x = work_right - WIDGET_GRID_ORIGIN_X_DIP - unit_w;
        Self { work_left, work_w, work_right, min_x, ox_left, max_left_unit_x, right_origin_unit_x, has_right_lattice: right_origin_unit_x > max_left_unit_x + 0.5 }
    }

    fn snap_left(self, raw_x: f32, cw: f32) -> f32 {
        snap_axis(raw_x, cw, self.work_left, self.work_w, WIDGET_GRID_ORIGIN_X_DIP, WIDGET_SLOT_STEP_DIP)
    }

    fn snap_right(self, raw_x: f32, cw: f32) -> f32 {
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left { return self.snap_left(raw_x, cw); }
        let max_k = ((ox_right - self.ox_left) / WIDGET_SLOT_STEP_DIP).floor().max(0.0);
        ox_right - ((ox_right - raw_x) / WIDGET_SLOT_STEP_DIP).round().clamp(0.0, max_k) * WIDGET_SLOT_STEP_DIP
    }

    fn is_aligned_left(self, x: f32) -> bool {
        let q = (x - self.ox_left) / WIDGET_SLOT_STEP_DIP;
        q >= -0.05 && ((q - q.round()).abs() * WIDGET_SLOT_STEP_DIP) <= 1.0
    }

    fn is_aligned_right_edge(self, right_edge: f32) -> bool {
        if !self.has_right_lattice { return false; }
        let q = (self.work_right - WIDGET_GRID_ORIGIN_X_DIP - right_edge) / WIDGET_SLOT_STEP_DIP;
        q >= -0.05 && ((q - q.round()).abs() * WIDGET_SLOT_STEP_DIP) <= 1.0
    }

    fn prefer_right(self, raw_x: f32, raw_y: f32, cw: f32, ch: f32, occupied: &[CardRectDip]) -> bool {
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left { return false; }
        let band = WIDGET_SLOT_STEP_DIP * 0.5;
        if raw_x <= self.ox_left + band { return false; }
        if raw_x + cw >= self.work_right - WIDGET_GRID_ORIGIN_X_DIP - band { return true; }
        let (reach, mut any_l, mut any_r) = (WIDGET_SLOT_STEP_DIP + 40.0, false, false);
        for o in occupied {
            if (o.x - (raw_x + cw)).max(raw_x - (o.x + o.w)) <= reach && (o.y - (raw_y + ch)).max(raw_y - (o.y + o.h)) <= reach {
                any_l |= self.is_aligned_left(o.x);
                any_r |= self.is_aligned_right_edge(o.x + o.w);
            }
        }
        match (any_l, any_r) { (false, true) => true, (true, false) => false, _ => raw_x + cw * 0.5 > self.work_left + self.work_w * 0.5 }
    }

    fn candidate_columns(self, cw: f32, prefer_right: bool) -> Vec<(f32, bool)> {
        let (step, max_right) = (WIDGET_SLOT_STEP_DIP, self.work_right - 8.0);
        let left: Vec<f32> = (0..64).map(|c| self.ox_left + c as f32 * step).take_while(|cx| cx + cw <= max_right + 0.5).collect();
        let ox_right = self.work_right - WIDGET_GRID_ORIGIN_X_DIP - cw;
        if !self.has_right_lattice || ox_right < self.ox_left {
            return left.into_iter().map(|cx| (cx, !prefer_right)).collect();
        }
        let right: Vec<f32> = (0..64).map(|r| ox_right - r as f32 * step).take_while(|cx| *cx >= self.ox_left - 0.5).collect();
        let (pri, sec) = if prefer_right { (right, left) } else { (left, right) };
        let mut out: Vec<(f32, bool)> = pri.into_iter().map(|cx| (cx, true)).collect();
        for cx in sec {
            if !out.iter().any(|(ex, _)| (*ex - cx).abs() <= 1.0) { out.push((cx, false)); }
        }
        out
    }
}

/// Snaps a desktop card's raw top-left coordinates to the `180 DIP` bilateral slot grid (or `16 DIP` accessory grid).
pub fn snap_card_to_grid(raw_x: f32, raw_y: f32, size: WidgetSize, work_area: [f32; 4]) -> (f32, f32) {
    let (cw, ch) = size.dimensions_dip();
    if size.is_accessory() {
        let s = WIDGET_ACCESSORY_STEP_DIP;
        return (snap_axis(raw_x, cw, work_area[0], work_area[2], WIDGET_GRID_ORIGIN_X_DIP, s), snap_axis(raw_y, ch, work_area[1], work_area[3], WIDGET_GRID_ORIGIN_Y_DIP, s));
    }
    let lat = HorizontalGridLattice::new(work_area);
    let gx = if lat.prefer_right(raw_x, raw_y, cw, ch, &[]) { lat.snap_right(raw_x, cw) } else { lat.snap_left(raw_x, cw) };
    (gx, snap_axis(raw_y, ch, work_area[1], work_area[3], WIDGET_GRID_ORIGIN_Y_DIP, WIDGET_SLOT_STEP_DIP))
}

fn settle_remaining(cards: &mut [(u64, f32, f32, WidgetSize)], placed: &mut Vec<CardRectDip>, settled: &mut [bool], work_area: [f32; 4]) {
    let (min_x, min_y, max_r, max_b) = (work_area[0] + 8.0, work_area[1] + 8.0, work_area[0] + work_area[2] - 8.0, work_area[1] + work_area[3] - 8.0);
    for (idx, (_, x, y, sz)) in cards.iter().enumerate() {
        if settled[idx] { continue; }
        let (w, h) = sz.dimensions_dip();
        let rect = CardRectDip { x: *x, y: *y, w, h };
        if rect.x >= min_x - 0.5 && rect.y >= min_y - 0.5 && rect.x + rect.w <= max_r + 0.5 && rect.y + rect.h <= max_b + 0.5
            && !placed.iter().any(|p| rect.collides_with_gap(*p, WIDGET_COLLISION_GAP_DIP))
        {
            placed.push(rect);
            settled[idx] = true;
        }
    }
    let mut pending: Vec<usize> = (0..cards.len()).filter(|&i| !settled[i]).collect();
    pending.sort_by(|&a, &b| cards[a].2.total_cmp(&cards[b].2).then_with(|| cards[a].1.total_cmp(&cards[b].1)).then_with(|| cards[a].0.cmp(&cards[b].0)));
    for idx in pending {
        let (_, x, y, sz) = cards[idx];
        let (nx, ny) = resolve_non_overlapping_position(x, y, sz, placed, work_area);
        cards[idx].1 = nx; cards[idx].2 = ny;
        let (w, h) = sz.dimensions_dip();
        placed.push(CardRectDip { x: nx, y: ny, w, h });
    }
}

/// Keeps `resized_card_id` anchored within `work_area` and relocates colliding siblings.
pub fn reflow_cards_after_resize(cards: &mut [(u64, f32, f32, WidgetSize)], resized_card_id: u64, work_area: [f32; 4]) {
    let Some(ai) = cards.iter().position(|(id, _, _, _)| *id == resized_card_id) else { return; };
    let sz = cards[ai].3;
    let (ax, ay) = snap_card_to_grid(cards[ai].1, cards[ai].2, sz, work_area);
    cards[ai].1 = ax; cards[ai].2 = ay;
    let (aw, ah) = sz.dimensions_dip();
    let (mut placed, mut settled) = (vec![CardRectDip { x: ax, y: ay, w: aw, h: ah }], vec![false; cards.len()]);
    settled[ai] = true;
    settle_remaining(cards, &mut placed, &mut settled, work_area);
}

/// Reconciles desktop widget cards against `work_area`, preserving right-lattice alignment and clamping overflow.
pub fn reconcile_cards_to_work_area(cards: &mut [(u64, f32, f32, WidgetSize)], prev_work_area: Option<[f32; 4]>, work_area: [f32; 4], migrate_legacy_right_clamped: bool) -> bool {
    if cards.is_empty() { return false; }
    let before: Vec<(f32, f32)> = cards.iter().map(|c| (c.1, c.2)).collect();
    let lat = HorizontalGridLattice::new(work_area);
    let (center_x, unit_w) = (lat.work_left + lat.work_w * 0.5, WidgetSize::Small.dimensions_dip().0);

    if migrate_legacy_right_clamped && lat.has_right_lattice {
        let (delta, legacy_r) = (lat.right_origin_unit_x - lat.max_left_unit_x, lat.max_left_unit_x + unit_w);
        if delta > 0.5 && cards.iter().any(|(_, x, _, sz)| !sz.is_accessory() && (*x + sz.dimensions_dip().0 * 0.5 > center_x) && ((*x + sz.dimensions_dip().0) - legacy_r).abs() <= 1.5) {
            for (_, x, _, sz) in cards.iter_mut().filter(|c| !c.3.is_accessory()) {
                let w = sz.dimensions_dip().0;
                if (*x + w * 0.5 > center_x) && lat.is_aligned_left(*x) && !lat.is_aligned_right_edge(*x + w) { *x += delta; }
            }
        }
    }
    if let Some(prev) = prev_work_area && ((prev[2] - work_area[2]).abs() > 0.5 || (prev[0] - work_area[0]).abs() > 0.5) {
        let p_lat = HorizontalGridLattice::new(prev);
        let p_ctr = p_lat.work_left + p_lat.work_w * 0.5;
        for (_, x, _, sz) in cards.iter_mut().filter(|c| !c.3.is_accessory()) {
            let w = sz.dimensions_dip().0;
            if (*x + w * 0.5 > p_ctr) && p_lat.is_aligned_right_edge(*x + w) {
                *x = (lat.work_right - (p_lat.work_right - (*x + w)) - w).max(lat.min_x);
            }
        }
    }
    let max_right = cards.iter().filter(|c| !c.3.is_accessory()).map(|(_, x, _, sz)| *x + sz.dimensions_dip().0).fold(f32::NEG_INFINITY, f32::max);
    if max_right > lat.work_right - 8.0 + 0.5 {
        let overflow = (max_right - (lat.work_right - WIDGET_GRID_ORIGIN_X_DIP).max(lat.min_x + unit_w)).max(0.0);
        if overflow > 0.5 {
            let floor_x = lat.ox_left.min(lat.min_x);
            for (_, x, _, sz) in cards.iter_mut().filter(|c| !c.3.is_accessory()) {
                if *x + sz.dimensions_dip().0 * 0.5 > center_x || *x + sz.dimensions_dip().0 > lat.work_right - 8.0 { *x = (*x - overflow).max(floor_x); }
            }
        }
    }
    let (mut placed, mut settled) = (Vec::with_capacity(cards.len()), vec![false; cards.len()]);
    settle_remaining(cards, &mut placed, &mut settled, work_area);
    cards.iter().zip(before).any(|((_, nx, ny, _), (ox, oy))| (*nx - ox).abs() > 0.5 || (*ny - oy).abs() > 0.5)
}

/// Finds the nearest collision-free grid slot for `(desired_x, desired_y, size)` inside `work_area`.
pub fn resolve_non_overlapping_position(desired_x: f32, desired_y: f32, size: WidgetSize, occupied: &[CardRectDip], work_area: [f32; 4]) -> (f32, f32) {
    let (cw, ch) = size.dimensions_dip();
    let lat = HorizontalGridLattice::new(work_area);
    let (sx, sy) = if size.is_accessory() { snap_card_to_grid(desired_x, desired_y, size, work_area) } else {
        let gx = if lat.prefer_right(desired_x, desired_y, cw, ch, occupied) { lat.snap_right(desired_x, cw) } else { lat.snap_left(desired_x, cw) };
        (gx, snap_axis(desired_y, ch, work_area[1], work_area[3], WIDGET_GRID_ORIGIN_Y_DIP, WIDGET_SLOT_STEP_DIP))
    };
    let cand = CardRectDip { x: sx, y: sy, w: cw, h: ch };
    if !occupied.iter().any(|r| cand.collides_with_gap(*r, WIDGET_COLLISION_GAP_DIP)) { return (sx, sy); }

    let cols = lat.candidate_columns(cw, !size.is_accessory() && lat.prefer_right(desired_x, desired_y, cw, ch, occupied));
    let (oy, max_b) = (work_area[1] + WIDGET_GRID_ORIGIN_Y_DIP, work_area[1] + work_area[3] - 8.0);
    let rows = ((work_area[3] - WIDGET_GRID_ORIGIN_Y_DIP - 8.0) / WIDGET_SLOT_STEP_DIP).floor().max(1.0) as i32 + 1;
    let mut best: Option<(f32, f32, f32)> = None;
    for r in 0..rows {
        let cy = oy + r as f32 * WIDGET_SLOT_STEP_DIP;
        if cy + ch > max_b + 0.5 { continue; }
        for &(cx, is_pri) in &cols {
            let rect = CardRectDip { x: cx, y: cy, w: cw, h: ch };
            if occupied.iter().any(|o| rect.collides_with_gap(*o, WIDGET_COLLISION_GAP_DIP)) { continue; }
            let dist = (cx - sx) * (cx - sx) + (cy - sy) * (cy - sy) + if is_pri { 0.0 } else { 64.0 };
            if best.is_none_or(|(_, _, bd)| dist < bd) { best = Some((cx, cy, dist)); }
        }
    }
    best.map_or((sx, sy), |(x, y, _)| (x, y))
}

/// Computes horizontal center `dotCx` for a Smart Stack's floating vertical dot indicator.
pub fn compute_stack_dot_center_x(card: CardRectDip, other_cards: &[CardRectDip], work_area_right: f32) -> f32 {
    let right_edge = card.x + card.w;
    let mut min_right = work_area_right;
    for o in other_cards {
        if o.y < card.y + card.h && o.y + o.h > card.y && o.x >= right_edge - 1.0 { min_right = min_right.min(o.x); }
    }
    (right_edge + (min_right - right_edge).clamp(10.0, 22.0) * 0.5).min(work_area_right - 4.0)
}

/// Identifies a merge target card/stack ID when dragging a same-size widget (`>= 38%` overlap).
pub fn find_merge_target_card(dragged_id: u64, dragged_rect: CardRectDip, dragged_size: WidgetSize, candidates: &[(u64, WidgetSize, CardRectDip)]) -> Option<u64> {
    if dragged_size.is_accessory() { return None; }
    candidates.iter().filter(|(id, sz, _)| *id != dragged_id && *sz == dragged_size)
        .filter_map(|(id, _, r)| { let ratio = dragged_rect.overlap_ratio(*r); (ratio >= STACK_MERGE_MIN_OVERLAP).then_some((*id, ratio)) })
        .max_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflow_clamps_right_edge_small_to_medium_resize_inside_work_area() {
        let wa = [0.0, 0.0, 560.0, 620.0];
        let mut cards = vec![(1, 24.0, 44.0, WidgetSize::Small), (2, 384.0, 44.0, WidgetSize::Small), (3, 384.0, 224.0, WidgetSize::Medium)];
        reflow_cards_after_resize(&mut cards, 3, wa);
        assert_eq!(cards[2].1, 204.0, "right-edge expansion snaps cleanly left onto 180px grid");
        assert!(cards[2].1 + WidgetSize::Medium.dimensions_dip().0 <= wa[2] - 8.0);
        assert_eq!(cards[0].1, 24.0);
    }

    #[test]
    fn reflow_relocates_colliding_sibling_when_card_grows_medium_to_large() {
        let mut cards = vec![(1, 24.0, 44.0, WidgetSize::Large), (2, 24.0, 224.0, WidgetSize::Medium), (3, 384.0, 44.0, WidgetSize::Small)];
        reflow_cards_after_resize(&mut cards, 1, [0.0, 0.0, 920.0, 720.0]);
        let r1 = CardRectDip { x: cards[0].1, y: cards[0].2, w: 344.0, h: 344.0 };
        let r2 = CardRectDip { x: cards[1].1, y: cards[1].2, w: 344.0, h: 164.0 };
        let r3 = CardRectDip { x: cards[2].1, y: cards[2].2, w: 164.0, h: 164.0 };
        assert!(!r1.collides_with_gap(r2, WIDGET_COLLISION_GAP_DIP) && !r1.collides_with_gap(r3, WIDGET_COLLISION_GAP_DIP) && !r2.collides_with_gap(r3, WIDGET_COLLISION_GAP_DIP));
        assert_eq!((cards[2].1, cards[2].2), (384.0, 44.0));
    }
}
