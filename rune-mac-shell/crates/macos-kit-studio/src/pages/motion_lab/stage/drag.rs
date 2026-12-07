//! Stage drag, click-to-leap, inertial flick-toss, and Free Lens roam handlers.

use std::time::Duration;

use rune::{Drag, Phase, Tx};
use shell_ui::optical_lab::{LAB_STAGE_DIP, LabSpecimenKind, rubber_band_asymptotic};

use crate::state::StudioState;

use super::super::layout::LAB_STAGE_DISPLAY_DIP;

fn to_stage_dip(px: f32) -> f32 {
    (px / LAB_STAGE_DISPLAY_DIP) * LAB_STAGE_DIP as f32
}

/// Interactive drag, click-to-leap, inertial flick-toss, `Option` 0.25x fine scrub, rubber-band
/// overscroll & Free Lens roam handler wired directly to `lab-1x-stage-canvas` (used in
/// `FreeLens` and shader debug channels; schedules `tx.wake_after(Duration::ZERO)` so animations
/// run smoothly at display refresh rate even after pointer input stops).
pub(super) fn handle_stage_drag(s: &mut StudioState, d: &mut Drag, tx: &mut Tx) {
    let sx = to_stage_dip(d.x);
    let sy = to_stage_dip(d.y);
    let fine_mul = if tx.mods().alt || s.option_alt_held {
        0.25_f32
    } else {
        1.0_f32
    };

    match d.phase {
        Phase::Down => handle_drag_down(s, sx, sy, tx),
        Phase::Move => handle_drag_move(s, d, sx, sy, fine_mul, tx),
        Phase::Up => handle_drag_up(s, d, sx, sy, tx),
    }
}

fn handle_drag_down(s: &mut StudioState, sx: f32, sy: f32, tx: &mut Tx) {
    let rm = s.theme.reduce_motion;
    let phys = s.lab_spec.physics;
    s.lab_dragging = true;
    s.lab_drag_start_pos = s.lab_osc.pos_spring.value;
    s.lab_drag_start_offset = s.lab_free_lens_offset;
    if s.lab_specimen == LabSpecimenKind::FreeLens {
        s.lab_free_lens_last_drag = Some((s.wall_clock_secs, sx, sy));
        s.lab_free_lens_drag_vel = [0.0, 0.0];
        s.lab_jelly.pointer_down(&phys, rm);
        s.lab_loupe_focus = None;
    } else {
        s.lab_loupe_focus = Some([sx.clamp(45.0, 315.0), sy.clamp(45.0, 315.0)]);
    }
    if phys.active_lock.is_none() {
        s.lab_osc.active_spring.set_target_with_motion(1.0, rm);
    }
    tx.instant();
    tx.wake_after(Duration::ZERO);
}

fn handle_drag_move(
    s: &mut StudioState,
    d: &Drag,
    sx: f32,
    sy: f32,
    fine_mul: f32,
    tx: &mut Tx,
) {
    let rm = s.theme.reduce_motion;
    let phys = s.lab_spec.physics;
    let dx_dip = to_stage_dip(d.x - d.start_x) * fine_mul;
    let dy_dip = to_stage_dip(d.y - d.start_y) * fine_mul;
    match s.lab_specimen {
        LabSpecimenKind::FreeLens => {
            let now = s.wall_clock_secs;
            if let Some((prev_t, prev_x, prev_y)) = s.lab_free_lens_last_drag {
                let dt_v = if now > prev_t {
                    (now - prev_t) as f32
                } else {
                    1.0 / 60.0
                }
                .max(0.008);
                let vx = ((sx - prev_x) / dt_v) * fine_mul;
                let vy = ((sy - prev_y) / dt_v) * fine_mul;
                s.lab_free_lens_drag_vel = [
                    s.lab_free_lens_drag_vel[0] * 0.45 + vx * 0.55,
                    s.lab_free_lens_drag_vel[1] * 0.45 + vy * 0.55,
                ];
            }
            s.lab_free_lens_last_drag = Some((now, sx, sy));
            s.lab_jelly.set_drag_target(dx_dip, dy_dip, &phys, rm);
            s.lab_free_lens_offset = s.lab_jelly.offset_dip();
            s.lab_loupe_focus = None;
        }
        LabSpecimenKind::Switch => {
            let raw = s.lab_drag_start_pos + dx_dip / 64.0;
            let damped = if rm {
                raw.clamp(0.0, 1.0)
            } else {
                rubber_band_asymptotic(raw, 0.0, 1.0, phys.rubber_limit, phys.rubber_coeff)
            };
            s.lab_osc.pos_spring.snap(damped);
            s.lab_switch_on = damped >= 0.5;
            s.lab_loupe_focus = None;
        }
        LabSpecimenKind::Slider => {
            let raw = s.lab_drag_start_pos + dx_dip / 244.0;
            let damped = if rm {
                raw.clamp(0.0, 1.0)
            } else {
                rubber_band_asymptotic(raw, 0.0, 1.0, phys.rubber_limit, phys.rubber_coeff)
            };
            s.lab_osc.pos_spring.snap(damped);
            s.lab_slider_val = damped.clamp(0.0, 1.0);
            s.lab_loupe_focus = None;
        }
        LabSpecimenKind::CenterSlider => {
            let raw = s.lab_drag_start_pos + dx_dip / 122.0;
            let damped = if rm {
                raw.clamp(-1.0, 1.0)
            } else {
                rubber_band_asymptotic(
                    raw,
                    -1.0,
                    1.0,
                    phys.rubber_limit * 2.0,
                    phys.rubber_coeff,
                )
            };
            s.lab_osc.pos_spring.snap(damped);
            s.lab_center_slider_val = damped.clamp(-1.0, 1.0);
            s.lab_loupe_focus = None;
        }
        LabSpecimenKind::Segmented => {
            let raw = s.lab_drag_start_pos + dx_dip / 90.0;
            let damped = if rm {
                raw.clamp(0.0, 2.0)
            } else {
                rubber_band_asymptotic(
                    raw,
                    0.0,
                    2.0,
                    phys.rubber_limit * 2.0,
                    phys.rubber_coeff,
                )
            };
            s.lab_osc.pos_spring.snap(damped);
            s.lab_segmented_idx = damped.round().clamp(0.0, 2.0) as usize;
            s.lab_loupe_focus = None;
        }
        LabSpecimenKind::SearchField
        | LabSpecimenKind::TextField
        | LabSpecimenKind::GlassButton
        | LabSpecimenKind::Popover12Way
        | LabSpecimenKind::FloatingBar => {
            s.lab_loupe_focus = Some([sx.clamp(45.0, 315.0), sy.clamp(45.0, 315.0)]);
        }
    }
    tx.instant();
    tx.wake_after(Duration::ZERO);
}

fn handle_drag_up(s: &mut StudioState, d: &Drag, sx: f32, sy: f32, tx: &mut Tx) {
    let rm = s.theme.reduce_motion;
    let phys = s.lab_spec.physics;
    s.lab_dragging = false;
    let moved = (d.x - d.start_x).hypot(d.y - d.start_y);
    if !d.cancelled() {
        match s.lab_specimen {
            LabSpecimenKind::Switch => {
                let target = if moved < 4.0 {
                    if s.lab_drag_start_pos >= 0.5 { 0.0 } else { 1.0 }
                } else if s.lab_osc.pos_spring.value >= 0.5 {
                    1.0
                } else {
                    0.0
                };
                s.lab_switch_on = target >= 0.5;
                s.lab_osc.set_position_target(target, &phys, rm);
            }
            LabSpecimenKind::Slider => {
                let clamped = s.lab_osc.pos_spring.value.clamp(0.0, 1.0);
                s.lab_slider_val = clamped;
                s.lab_osc.set_position_target(clamped, &phys, rm);
            }
            LabSpecimenKind::CenterSlider => {
                let clamped = s.lab_osc.pos_spring.value.clamp(-1.0, 1.0);
                s.lab_center_slider_val = clamped;
                s.lab_osc.set_position_target(clamped, &phys, rm);
            }
            LabSpecimenKind::Segmented => {
                let target = if moved < 4.0 {
                    ((s.lab_drag_start_pos.round() as i32 + 1) % 3) as f32
                } else {
                    s.lab_osc.pos_spring.value.round().clamp(0.0, 2.0)
                };
                s.lab_segmented_idx = target.round().clamp(0.0, 2.0) as usize;
                s.lab_osc.set_position_target(target, &phys, rm);
            }
            LabSpecimenKind::FreeLens => {
                if moved < 4.0 {
                    s.lab_jelly.click_leap_to(sx - 180.0, sy - 180.0, &phys, rm);
                } else {
                    s.lab_jelly.pointer_up_with_velocity(
                        false,
                        s.lab_free_lens_drag_vel[0],
                        s.lab_free_lens_drag_vel[1],
                        &phys,
                        rm,
                    );
                }
                s.lab_free_lens_offset = s.lab_jelly.offset_dip();
            }
            LabSpecimenKind::SearchField
            | LabSpecimenKind::TextField
            | LabSpecimenKind::GlassButton
            | LabSpecimenKind::Popover12Way
            | LabSpecimenKind::FloatingBar => {}
        }
    } else if s.lab_specimen == LabSpecimenKind::FreeLens {
        s.lab_jelly.pointer_up(true, &phys, rm);
        s.lab_free_lens_offset = s.lab_jelly.offset_dip();
    }
    s.lab_free_lens_last_drag = None;
    if phys.active_lock.is_none() {
        s.lab_osc.active_spring.set_target_with_motion(0.0, rm);
    }
    tx.instant();
    tx.wake_after(Duration::ZERO);
}
