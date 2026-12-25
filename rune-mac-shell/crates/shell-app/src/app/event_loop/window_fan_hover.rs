//! Dock Window Fan hover-dwell (`400 ms`) and `150 ms` seam-crossing grace ticker.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_ui::{MotionConfig, is_virtual_apps_launcher_id};

use crate::layout::ShellWindowLayout;
use crate::popovers::{PopoverController, PopoverMonitorContext, open_window_fan_on_monitor};
use crate::state::{
    DockSlotHit, ShellRuntime, WINDOW_FAN_MIN_WINDOWS, WindowFanAction, WindowFanHoveredSlot,
    WindowFanTickInput,
};

use super::super::dock_compositor::is_escape_key_down;

pub(super) struct WindowFanTickCtx<'a> {
    pub(super) now_ms: u64,
    pub(super) cursor_opt: Option<(i32, i32)>,
    pub(super) is_migrating: bool,
    pub(super) dock_drag_active: bool,
    pub(super) dock_layout: &'a ShellWindowLayout,
    pub(super) dock_scale: f32,
    pub(super) motion_cfg: &'a MotionConfig,
    pub(super) runtime: &'a Arc<ShellRuntime>,
    pub(super) popovers: &'a Arc<Mutex<PopoverController>>,
}

pub(super) fn tick_window_fan_hover(ctx: &WindowFanTickCtx<'_>) -> bool {
    let hovered_fan_target = find_hovered_fan_target(ctx);
    let (non_fan_open, fan_card_rect) = ctx
        .popovers
        .try_lock()
        .map(|p| {
            (
                p.is_non_fan_popover_open(),
                p.is_window_fan_open()
                    .then(|| p.active_card_rect_px())
                    .flatten(),
            )
        })
        .unwrap_or((false, None));
    let cursor_in_fan_card = fan_card_rect.is_some_and(|r| {
        ctx.cursor_opt.is_some_and(|(cx, cy)| {
            if r.contains(cx, cy) {
                return true;
            }
            // Keep open across the MacDock-style outer margin (`18 DIP`) and travel corridor
            // between the hovered Dock icon and the bottom of the fanned card arc.
            let slack = (18.0 * ctx.dock_scale).round() as i32;
            let corridor_bottom = r.bottom + (40.0 * ctx.dock_scale).round() as i32;
            cx >= r.left - slack
                && cx <= r.right + slack
                && cy >= r.top - slack
                && cy <= corridor_bottom
        })
    });
    let fan_dwell_ms = u64::from(ctx.motion_cfg.tunables.dock_window_fan_dwell_ms);
    let fan_mon_ctx = hovered_fan_target.as_ref().map(|(_, mon_ctx)| *mon_ctx);
    let fan_slot = hovered_fan_target.map(|(slot, _)| slot);
    let fan_hover_active = fan_slot
        .as_ref()
        .is_some_and(|s| s.window_count >= WINDOW_FAN_MIN_WINDOWS)
        || cursor_in_fan_card
        || fan_card_rect.is_some();
    let active_fan_app_has_windows = ctx
        .runtime
        .active_window_fan_target()
        .is_none_or(|(_, app_id)| {
            ctx.runtime
                .find_dock_entry_by_app_id(&app_id)
                .is_some_and(|e| e.windows.len() >= WINDOW_FAN_MIN_WINDOWS)
        });
    let fan_action = ctx.runtime.tick_window_fan(WindowFanTickInput {
        now_ms: ctx.now_ms,
        dwell_ms: fan_dwell_ms,
        hovered_slot: fan_slot,
        cursor_in_fan_card,
        suppressed_by_ui: ctx.dock_drag_active
            || non_fan_open
            || is_escape_key_down()
            || !active_fan_app_has_windows,
    });
    dispatch_window_fan_action(fan_action, fan_mon_ctx, ctx.runtime, ctx.popovers);
    fan_hover_active
}

fn find_hovered_fan_target(
    ctx: &WindowFanTickCtx<'_>,
) -> Option<(WindowFanHoveredSlot, PopoverMonitorContext)> {
    let (cx, cy) = ctx.cursor_opt?;
    let dock_hidden = ctx.runtime.dock_currently_hidden.load(Ordering::Acquire);
    let dock_hwnd = ctx.runtime.dock_hwnd();
    if dock_hidden || dock_hwnd == 0 || ctx.is_migrating {
        return None;
    }
    let (wx, wy) = ctx.dock_layout.dock_pos_px;
    let (ww, wh) = (
        ctx.dock_layout.dock_size_px.0 as i32,
        ctx.dock_layout.dock_size_px.1 as i32,
    );
    if cx < wx || cx >= wx + ww || cy < wy || cy >= wy + wh {
        return None;
    }
    let lx = (cx - wx) as f32 / ctx.dock_scale;
    let ly = (cy - wy) as f32 / ctx.dock_scale;
    let Some(DockSlotHit::App {
        entry,
        anchor_x_dip,
        ..
    }) = ctx.runtime.hit_test_dock_slot_dip(lx, ly)
    else {
        return None;
    };
    if is_virtual_apps_launcher_id(&entry.app_id) {
        return None;
    }
    Some((
        WindowFanHoveredSlot {
            monitor_hmonitor: ctx.runtime.active_dock_monitor(),
            app_id: entry.app_id,
            window_count: entry.windows.len(),
            anchor_x_dip,
        },
        PopoverMonitorContext::active_dock(ctx.runtime),
    ))
}

fn dispatch_window_fan_action(
    fan_action: WindowFanAction,
    fan_mon_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    match fan_action {
        WindowFanAction::Open {
            monitor_hmonitor,
            app_id,
            anchor_x_dip,
        } => {
            if let Some(mon_ctx) = fan_mon_ctx {
                runtime.mark_window_fan_opened(monitor_hmonitor, app_id.clone());
                let rt_ui = Arc::clone(runtime);
                let pop_ui = Arc::clone(popovers);
                runtime.menubar_handle.update(move |_, _| {
                    if !open_window_fan_on_monitor(
                        &app_id,
                        anchor_x_dip,
                        mon_ctx,
                        &rt_ui,
                        &pop_ui,
                    ) {
                        rt_ui.dismiss_window_fan_visit();
                    }
                });
                runtime.wake_menubar_surface();
            }
        }
        WindowFanAction::Close => {
            let rt_ui = Arc::clone(runtime);
            let pop_ui = Arc::clone(popovers);
            runtime.menubar_handle.update(move |_, _| {
                if let Ok(mut ctrl) = pop_ui.lock() {
                    ctrl.close_window_fan_only(&rt_ui);
                }
            });
            runtime.wake_menubar_surface();
        }
        WindowFanAction::None => {}
    }
}
