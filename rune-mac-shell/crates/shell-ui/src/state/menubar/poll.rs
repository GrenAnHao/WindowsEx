use crate::motion::{
    MENUBAR_INACTIVE_FOREGROUND_ALPHA, SPRING_MENUBAR_FOCUS, SPRING_MENUBAR_POLARITY,
    SPRING_TRAY_EXPAND, SPRING_TRAY_REORDER,
};
use crate::tray_strip::TrayTooltipCommand;

use super::state::MenuBarState;

/// Frame poll hook for `MenuBarState` — steps `SPRING_TRAY_EXPAND` (`T = 0.18s, zeta = 0.94`),
/// `SPRING_TRAY_REORDER` (`T = 0.14s, zeta = 0.95`), polarity/focus springs, and evaluates
/// `TrayTooltipFsm` hover dwell / adjacent-switch debounce timers.
pub fn menubar_poll(s: &mut MenuBarState, now: f64, tx: &mut rune::Tx) -> bool {
    let dt = s
        .last_tray_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    let step_dt = dt;
    s.last_tray_poll_now = Some(now);

    let mut changed = false;
    changed |= step_tray_expand_spring(s, step_dt);
    changed |= step_tray_reorder_springs(s, step_dt);
    changed |= step_tray_auto_peek_spring(s, step_dt);
    changed |= step_polarity_and_focus_springs(s, step_dt);

    if s.tray_anchors.len() > s.tray_items.len() || s.tray_rects.len() > s.tray_items.len() {
        s.prune_stale_tray_geometry();
    }

    if let Some(cmd) = s.tray_tooltip.set_suppressed(
        s.tray_animating() || s.tray_peek_animating() || s.is_tray_dragging(),
        now,
    ) {
        dispatch_tray_tooltip_command(s, cmd);
    }
    if let Some(cmd) = s.tray_tooltip.tick(now) {
        dispatch_tray_tooltip_command(s, cmd);
    }

    if s.tray_animating()
        || s.tray_peek_animating()
        || s.tray_reorder_animating()
        || s.polarity_animating()
        || s.focus_alpha_animating()
    {
        tx.wake_after(std::time::Duration::ZERO);
    } else {
        s.last_tray_poll_now = None;
        if let Some(deadline) = s.tray_tooltip.next_deadline() {
            tx.wake_after(std::time::Duration::from_secs_f64(
                (deadline - now).max(0.0),
            ));
        }
    }

    changed
}

fn step_tray_expand_spring(s: &mut MenuBarState, step_dt: f32) -> bool {
    let desired = if s.tray_expanded { 1.0 } else { 0.0 };
    if !s.tray_anim_armed {
        if s.tray_anim.pos != desired {
            s.tray_anim.snap(desired);
        }
        return false;
    }
    if (s.tray_anim.target - desired).abs() > 1e-4 {
        s.tray_anim.retarget(desired);
    }
    let mut changed = s
        .tray_anim
        .step_with_motion(SPRING_TRAY_EXPAND, step_dt, s.reduce_motion);
    if s.tray_anim.settled {
        s.tray_anim_armed = false;
        changed = true;
    }
    changed
}

fn step_tray_reorder_springs(s: &mut MenuBarState, step_dt: f32) -> bool {
    if s.tray_slot_springs.is_empty() && s.tray_divider_spring.is_none() {
        return false;
    }
    let mut changed = false;
    for sp in s.tray_slot_springs.values_mut() {
        changed |= sp.step_with_motion(SPRING_TRAY_REORDER, step_dt, s.reduce_motion);
    }
    if let Some(ref mut div_sp) = s.tray_divider_spring {
        changed |= div_sp.step_with_motion(SPRING_TRAY_REORDER, step_dt, s.reduce_motion);
    }
    if !s.is_tray_dragging() && !s.tray_reorder_animating() {
        s.tray_slot_springs.clear();
        s.tray_divider_spring = None;
    }
    changed
}

fn step_tray_auto_peek_spring(s: &mut MenuBarState, step_dt: f32) -> bool {
    let peek_cap = s.tray_capacity();
    let active_peek_ids = s.active_blinking_collapsible_ids(peek_cap);
    let in_full_expand = s.tray_expanded || s.tray_animating() || s.is_tray_dragging();
    let want_peek = !in_full_expand && !active_peek_ids.is_empty();
    if !active_peek_ids.is_empty() {
        s.tray_peek_last_ids = active_peek_ids;
    }
    let desired_peek = if want_peek { 1.0 } else { 0.0 };
    if in_full_expand {
        if s.tray_peek_anim.pos != 0.0 || s.tray_peek_anim_armed {
            s.tray_peek_anim.snap(0.0);
            s.tray_peek_anim_armed = false;
        }
        false
    } else if !s.tray_peek_anim_armed {
        if (s.tray_peek_anim.pos - desired_peek).abs() > 1e-4 {
            s.tray_peek_anim.snap(desired_peek);
            if desired_peek <= 0.0 {
                s.tray_peek_last_ids.clear();
                s.prune_stale_tray_geometry();
            }
            true
        } else {
            false
        }
    } else {
        if (s.tray_peek_anim.target - desired_peek).abs() > 1e-4 {
            s.tray_peek_anim.retarget(desired_peek);
        }
        let mut changed =
            s.tray_peek_anim
                .step_with_motion(SPRING_TRAY_EXPAND, step_dt, s.reduce_motion);
        if s.tray_peek_anim.settled {
            s.tray_peek_anim_armed = false;
            if desired_peek <= 0.0 {
                s.tray_peek_last_ids.clear();
                s.prune_stale_tray_geometry();
            }
            changed = true;
        }
        changed
    }
}

fn step_polarity_and_focus_springs(s: &mut MenuBarState, step_dt: f32) -> bool {
    let mut changed = false;
    let desired_polarity = if s.light_wallpaper_top { 1.0 } else { 0.0 };
    if !s.light_wallpaper_blend_armed {
        if s.light_wallpaper_blend.pos != desired_polarity {
            s.light_wallpaper_blend.snap(desired_polarity);
        }
    } else {
        if (s.light_wallpaper_blend.target - desired_polarity).abs() > 1e-4 {
            s.light_wallpaper_blend.retarget(desired_polarity);
        }
        changed |= s.light_wallpaper_blend.step_with_motion(
            SPRING_MENUBAR_POLARITY,
            step_dt,
            s.reduce_motion,
        );
        if s.light_wallpaper_blend.settled {
            s.light_wallpaper_blend_armed = false;
            changed = true;
        }
    }

    let desired_focus_alpha = if s.is_active_monitor {
        1.0
    } else {
        MENUBAR_INACTIVE_FOREGROUND_ALPHA
    };
    if !s.focus_alpha_armed {
        if (s.focus_alpha_spring.pos - desired_focus_alpha).abs() > 1e-4 {
            s.focus_alpha_spring.snap(desired_focus_alpha);
        }
    } else {
        if (s.focus_alpha_spring.target - desired_focus_alpha).abs() > 1e-4 {
            s.focus_alpha_spring.retarget(desired_focus_alpha);
        }
        changed |= s.focus_alpha_spring.step_with_motion(
            SPRING_MENUBAR_FOCUS,
            step_dt,
            s.reduce_motion,
        );
        if s.focus_alpha_spring.settled {
            s.focus_alpha_armed = false;
            changed = true;
        }
    }
    changed
}

fn dispatch_tray_tooltip_command(s: &MenuBarState, cmd: TrayTooltipCommand) {
    let on_hover = s.callbacks.on_tray_hover.as_ref();
    let on_hard_hide = s.callbacks.on_tray_tooltip_hard_hide.as_ref();
    match cmd {
        TrayTooltipCommand::HardHide => {
            if let Some(cb) = on_hard_hide {
                cb();
            } else if let Some(cb) = on_hover {
                cb(None);
            }
        }
        TrayTooltipCommand::Hide => {
            if let Some(cb) = on_hover {
                cb(None);
            }
        }
        TrayTooltipCommand::Show { id } => {
            let Some(cb) = on_hover else {
                return;
            };
            let tip = s
                .tray_items
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.tooltip.as_str())
                .unwrap_or("");
            let anchor = s
                .tray_anchors
                .get(&id)
                .copied()
                .unwrap_or_else(|| (s.anchors.control_center_x - 32.0).max(24.0));
            cb(Some((id.as_str(), tip, anchor)));
        }
    }
}
