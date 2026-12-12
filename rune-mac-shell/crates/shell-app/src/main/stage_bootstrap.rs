//! Post-Frame-0 initialization for Stage Manager (`T1..T4` services, Dock fallback icon reuse,
//! external popover dismissal, and `Win+Shift+M` global toggle hotkey).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use shell_compositor::{
    CompositorHotkeySpec, GlobalHotkeyGuard, HOTKEY_MOD_NOREPEAT, HOTKEY_MOD_SHIFT,
    HOTKEY_MOD_WIN,
};

use crate::app::safety::LiveServices;
use crate::os_services::stage_manager::icon_extractor::DockIconLookupFn;
use crate::os_services::stage_manager::service::{DismissPopoversFn, StageManagerService};
use crate::popovers::{PopoverController, build_control_center_state};
use crate::state::ShellRuntime;

pub(super) fn start_stage_manager_and_hotkey(
    stop_boot: &Arc<AtomicBool>,
    rt_boot: &Arc<ShellRuntime>,
    pop_boot: &Arc<Mutex<PopoverController>>,
    services_arc: &Arc<Mutex<LiveServices>>,
) {
    if stop_boot.load(Ordering::Acquire) {
        return;
    }
    let pop_for_sm = Arc::downgrade(pop_boot);
    let rt_for_pop_dismiss = Arc::downgrade(rt_boot);
    let dismiss_popovers: DismissPopoversFn = Arc::new(move || {
        let Some(rt_up) = rt_for_pop_dismiss.upgrade() else {
            return;
        };
        let pop_weak = pop_for_sm.clone();
        let rt_ui = Arc::clone(&rt_up);
        rt_up.popover_handle.update(move |state, _| {
            if let Some(pop_arc) = pop_weak.upgrade()
                && let Ok(mut ctrl) = pop_arc.lock()
                && ctrl.active_source.is_some()
            {
                ctrl.close_with_state(state, &rt_ui);
            }
        });
    });
    rt_boot.set_dismiss_popovers_callback(Arc::clone(&dismiss_popovers));

    let rt_for_icons = Arc::downgrade(rt_boot);
    let dock_icon_lookup: DockIconLookupFn = Arc::new(move |_hwnd, app_key| {
        let rt_up = rt_for_icons.upgrade()?;
        let img = rt_up.icon_store.dock_fallback_rgba(app_key)?;
        Some((img.width, img.height, img.rgba))
    });

    match StageManagerService::start(
        rt_boot.own_hwnds_vec(),
        Some(dock_icon_lookup),
        Some(dismiss_popovers),
    ) {
        Ok(svc_inst) => {
            let sm_handle = svc_inst.handle();
            rt_boot.set_stage_manager_handle(Some(sm_handle.clone()));
            rt_boot.sync_stage_manager_anchors();
            sm_handle.set_reduce_motion_override(rt_boot.effective_reduce_motion());
            if let Ok(mut svc) = services_arc.lock() {
                svc._stage_manager_service = Some(svc_inst);
            }
            const STAGE_MGR_HOTKEY_ID: i32 = 0x534D;
            const VK_M_U32: u32 = 0x4D;
            let specs = vec![CompositorHotkeySpec::new(
                STAGE_MGR_HOTKEY_ID,
                HOTKEY_MOD_WIN | HOTKEY_MOD_SHIFT | HOTKEY_MOD_NOREPEAT,
                VK_M_U32,
                "Win+Shift+M",
            )];
            let rt_sm = Arc::clone(rt_boot);
            match GlobalHotkeyGuard::start(
                specs,
                Arc::new(move |_| {
                    let _ = sm_handle.toggle_enabled();
                    let next_cc = build_control_center_state(&rt_sm);
                    rt_sm.popover_handle.update_if(move |state, _| match &state.content {
                        shell_ui::PopoverContent::ControlCenter(cur) if *cur != next_cc => {
                            state.update_control_center(next_cc);
                            true
                        }
                        _ => false,
                    });
                }),
            ) {
                Ok(guard) => {
                    if !stop_boot.load(Ordering::Acquire)
                        && let Ok(mut svc) = services_arc.lock()
                    {
                        svc._stage_manager_hotkey = Some(guard);
                    }
                }
                Err(err) => {
                    eprintln!("[shell-app] GlobalHotkeyGuard(Win+Shift+M) failed: {err}");
                }
            }
        }
        Err(err) => {
            eprintln!("[shell-app] StageManagerService::start failed: {err}");
        }
    }
}
