//! Cross-monitor Dock reposition and Home Indicator wake dispatch helpers.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_win32::DisplayDescriptor;

use crate::multi_monitor::compute_monitor_shell_layout;
use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::super::dock_compositor::{
    DockCompositorState, PendingDockPostAction, PendingDockReposition, enqueue_dock_reposition,
    publish_live_dock_monitor_width_dip,
};

fn dispatch_dock_reposition_with_post_action(
    target: DisplayDescriptor,
    post_action: Option<PendingDockPostAction>,
    next_hidden: bool,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let (app_count, dock_cfg) = {
        let guard = runtime
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        (guard.len(), runtime.current_dock_layout_config(&guard))
    };
    let next_layout = compute_monitor_shell_layout(target.metrics, app_count, dock_cfg);
    publish_live_dock_monitor_width_dip(next_layout.monitor_width_dip());
    runtime.update_active_dock_layout(target.hmonitor, next_layout);
    runtime
        .dock_currently_hidden
        .store(next_hidden, Ordering::Release);
    if next_hidden {
        runtime.dock_peek_active.store(false, Ordering::Release);
    }

    if runtime.is_dock_popover_open() {
        let rt_close = Arc::clone(runtime);
        let pop_ui = Arc::clone(popovers);
        runtime.dock_handle.update(move |_, _| {
            if rt_close.is_dock_popover_open()
                && let Ok(mut ctrl) = pop_ui.try_lock()
            {
                ctrl.close(&rt_close);
            }
        });
    }

    enqueue_dock_reposition(
        PendingDockReposition {
            layout: next_layout,
            preserve_zorder: true,
            post_action,
        },
        Some(dock_compositor),
        runtime,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dispatch_dock_reposition_to_target(
    target: DisplayDescriptor,
    animate_present: bool,
    present_duration_ms: u64,
    reduce_motion: bool,
    remain_hidden_if_snap: bool,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let next_hidden = !animate_present && remain_hidden_if_snap;
    let fade_ms = if reduce_motion { 75 } else { 0 };
    let post_action = if animate_present {
        Some(PendingDockPostAction::AnimatePresent {
            duration_ms: present_duration_ms.min(u64::from(u32::MAX)) as u32,
            fade_ms,
        })
    } else {
        Some(PendingDockPostAction::SnapHidden {
            remain_hidden: remain_hidden_if_snap,
        })
    };
    dispatch_dock_reposition_with_post_action(
        target,
        post_action,
        next_hidden,
        runtime,
        dock_compositor,
        popovers,
    );
}

pub(crate) fn dispatch_dock_wake_from_home_indicator_to_target(
    target: DisplayDescriptor,
    runtime: &Arc<ShellRuntime>,
    dock_compositor: &Arc<Mutex<DockCompositorState>>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    dispatch_dock_reposition_with_post_action(
        target,
        Some(PendingDockPostAction::WakeFromHomeIndicator),
        false,
        runtime,
        dock_compositor,
        popovers,
    );
}
