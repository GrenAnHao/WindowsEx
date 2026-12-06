use super::super::math::popover_safe_arrow_offset;
use super::super::spec::{LabSpecimenKind, PopoverArrowSide};
use super::{LAB_STAGE_DIP, LabRenderRequest, SpecimenGeometryDip};

/// Computes exact stage-local DIP geometry for Pass 2 lens/glass & Pass 1 rest knob.
pub fn resolve_specimen_geometry(req: &LabRenderRequest) -> SpecimenGeometryDip {
    let cx = LAB_STAGE_DIP as f32 * 0.5;
    let cy = LAB_STAGE_DIP as f32 * 0.5;
    let sx = req.velocity_stretch_x.clamp(1.0, 1.18);
    let sy = 1.0 / sx.sqrt();
    let p = req.active_presence.clamp(0.0, 1.0);
    let exp_mul = (req.lens_expand_scale / 1.55).clamp(0.75, 1.35);

    match req.specimen {
        LabSpecimenKind::Switch => resolve_switch_geometry(req, cx, cy, sx, sy, p, exp_mul),
        LabSpecimenKind::Slider | LabSpecimenKind::CenterSlider => {
            resolve_slider_geometry(req, cx, cy, sx, sy, p, exp_mul)
        }
        LabSpecimenKind::Segmented => resolve_segmented_geometry(req, cx, cy, sx, sy, p),
        LabSpecimenKind::SearchField => {
            let swell = 1.0 + 0.03 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [126.0 * swell * sx, 22.0 * swell * sy],
                corner_radius: 22.0 * swell,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::TextField => {
            let swell = 1.0 + 0.03 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [124.0 * swell * sx, 21.0 * swell * sy],
                corner_radius: 11.0,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::GlassButton => {
            let base_w = 184.0_f32;
            let base_h = 56.0_f32;
            let swell = 1.0 + 0.06 * p;
            SpecimenGeometryDip {
                lens_center: [cx, cy],
                lens_half: [base_w * 0.5 * swell * sx, base_h * 0.5 * swell * sy],
                corner_radius: 18.0,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
        LabSpecimenKind::FloatingBar => SpecimenGeometryDip {
            lens_center: [cx, cy],
            lens_half: [134.0 * sx, 43.0 * sy],
            corner_radius: 22.0,
            rest_knob: None,
            arrow_side: PopoverArrowSide::None,
            arrow_offset_dip: 0.0,
        },
        LabSpecimenKind::Popover12Way => resolve_popover_geometry(req, cx, cy),
        LabSpecimenKind::FreeLens => {
            let w = 144.0_f32;
            let h = 88.0_f32;
            SpecimenGeometryDip {
                lens_center: [
                    (cx + req.free_lens_offset_dip[0]).clamp(74.0, LAB_STAGE_DIP as f32 - 74.0),
                    (cy + req.free_lens_offset_dip[1]).clamp(50.0, LAB_STAGE_DIP as f32 - 50.0),
                ],
                lens_half: [w * 0.5, h * 0.5],
                corner_radius: h * 0.5,
                rest_knob: None,
                arrow_side: PopoverArrowSide::None,
                arrow_offset_dip: 0.0,
            }
        }
    }
}

fn resolve_switch_geometry(
    req: &LabRenderRequest,
    cx: f32,
    cy: f32,
    sx: f32,
    sy: f32,
    p: f32,
    exp_mul: f32,
) -> SpecimenGeometryDip {
    // Large XL switch track (`128×58 DIP`) centered for crystal inspection.
    let track_w = 128.0_f32;
    let rest_w = 74.0_f32;
    let rest_h = 48.0_f32;
    let clicked_w = (104.0_f32 * exp_mul).clamp(80.0, 136.0);
    let clicked_h = (74.0_f32 * exp_mul).clamp(54.0, 96.0);
    let travel = track_w - rest_w - 10.0;
    let t = req.position;
    let rest_cx = (cx - travel * 0.5) + t * travel;
    let clicked_travel = track_w - clicked_w + 24.0;
    let lens_cx = (cx - clicked_travel * 0.5) + t * clicked_travel;
    let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
    let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
    SpecimenGeometryDip {
        lens_center: [rest_cx + (lens_cx - rest_cx) * p, cy],
        lens_half: [cur_w * 0.5, cur_h * 0.5],
        corner_radius: cur_h * 0.5,
        rest_knob: Some([rest_cx, cy, rest_w * 0.5, rest_h * 0.5]),
        arrow_side: PopoverArrowSide::None,
        arrow_offset_dip: 0.0,
    }
}

fn resolve_slider_geometry(
    req: &LabRenderRequest,
    cx: f32,
    cy: f32,
    sx: f32,
    sy: f32,
    p: f32,
    exp_mul: f32,
) -> SpecimenGeometryDip {
    let track_w = 244.0_f32;
    let rest_w = 40.0_f32;
    let rest_h = 28.0_f32;
    let clicked_w = (62.0_f32 * exp_mul).clamp(46.0, 86.0);
    let clicked_h = (44.0_f32 * exp_mul).clamp(32.0, 62.0);
    let u = if req.specimen == LabSpecimenKind::CenterSlider {
        (req.position * 0.5 + 0.5).clamp(-0.12, 1.12)
    } else {
        req.position.clamp(-0.12, 1.12)
    };
    let knob_cx = (cx - track_w * 0.5) + u * track_w;
    let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
    let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
    SpecimenGeometryDip {
        lens_center: [knob_cx, cy],
        lens_half: [cur_w * 0.5, cur_h * 0.5],
        corner_radius: cur_h * 0.5,
        rest_knob: Some([knob_cx, cy, rest_w * 0.5, rest_h * 0.5]),
        arrow_side: PopoverArrowSide::None,
        arrow_offset_dip: 0.0,
    }
}

fn resolve_segmented_geometry(
    req: &LabRenderRequest,
    cx: f32,
    cy: f32,
    sx: f32,
    sy: f32,
    p: f32,
) -> SpecimenGeometryDip {
    let track_w = 270.0_f32;
    let seg_w = track_w / 3.0;
    let u = req.position.clamp(-0.15, 2.15);
    let left_x = cx - track_w * 0.5;
    let seg_cx = left_x + seg_w * 0.5 + u * seg_w;
    let rest_w = seg_w - 6.0;
    let rest_h = 34.0_f32;
    let clicked_w = seg_w + 10.0;
    let clicked_h = 46.0_f32;
    let cur_w = (rest_w + (clicked_w - rest_w) * p) * sx;
    let cur_h = (rest_h + (clicked_h - rest_h) * p) * sy;
    SpecimenGeometryDip {
        lens_center: [seg_cx, cy],
        lens_half: [cur_w * 0.5, cur_h * 0.5],
        corner_radius: cur_h * 0.5,
        rest_knob: Some([seg_cx, cy, rest_w * 0.5, rest_h * 0.5]),
        arrow_side: PopoverArrowSide::None,
        arrow_offset_dip: 0.0,
    }
}

fn resolve_popover_geometry(req: &LabRenderRequest, cx: f32, cy: f32) -> SpecimenGeometryDip {
    let body_w = 228.0_f32;
    let body_h = 148.0_f32;
    let corner_r = 22.0_f32;
    let half = [body_w * 0.5, body_h * 0.5];
    let arrow_off = popover_safe_arrow_offset(
        half,
        corner_r,
        req.popover_side,
        req.popover_align,
        22.0,
        5.0,
        1.0,
    );
    let center_shift = match req.popover_side {
        PopoverArrowSide::Top => [0.0, 8.0],
        PopoverArrowSide::Bottom => [0.0, -8.0],
        PopoverArrowSide::Left => [8.0, 0.0],
        PopoverArrowSide::Right => [-8.0, 0.0],
        PopoverArrowSide::None => [0.0, 0.0],
    };
    SpecimenGeometryDip {
        lens_center: [cx + center_shift[0], cy + center_shift[1]],
        lens_half: half,
        corner_radius: corner_r,
        rest_knob: None,
        arrow_side: req.popover_side,
        arrow_offset_dip: arrow_off,
    }
}
