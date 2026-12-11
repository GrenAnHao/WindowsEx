//! `PopoverDismissTarget` computation and `OutsideClickDismissGuard` lifecycle management.

use std::sync::{Arc, Mutex};

use shell_compositor::{
    OutsideClickDismissGuard, OutsideClickDismissOptions, PopoverAnchor, PopoverDismissTarget,
    RectPx, local_dip_rect_to_screen_px,
};
use shell_ui::{
    DOCK_BOTTOM_MARGIN_DIP, MenuBarTriggerKind,
    menubar::{menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor},
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

use crate::layout::ShellWindowLayout;
use crate::state::ShellRuntime;

use super::source::ActivePopoverSource;
use super::state::PopoverController;

struct DismissTargetBase {
    popover_hwnd: isize,
    fallback_popover_rect_px: RectPx,
    anchor: PopoverAnchor,
    trigger_owner_hwnd: isize,
    layout: ShellWindowLayout,
    scale: f32,
}

fn build_menubar_dismiss_target(
    base: DismissTargetBase,
    kind: MenuBarTriggerKind,
    trigger_monitor_id: isize,
) -> PopoverDismissTarget {
    let anchor_x_dip = match base.anchor {
        PopoverAnchor::BelowMenuBar { anchor_x_dip, .. } => anchor_x_dip,
        PopoverAnchor::TopRight { .. } | PopoverAnchor::AboveDock { .. } => {
            let bar_w = base.layout.menubar_size_dip.0;
            match kind {
                MenuBarTriggerKind::Clock => (bar_w - 64.0).max(0.0),
                MenuBarTriggerKind::ControlCenter => (bar_w - 150.0).max(0.0),
                MenuBarTriggerKind::Battery => (bar_w - 205.0).max(0.0),
                MenuBarTriggerKind::Network => (bar_w - 245.0).max(0.0),
                _ => 20.0,
            }
        }
    };
    let per_mon = menubar_trigger_rects_dip_for_monitor(trigger_monitor_id, kind, anchor_x_dip);
    let trigger_local_rects_dip = if per_mon.is_empty() {
        menubar_trigger_rects_dip(kind, anchor_x_dip)
    } else {
        per_mon
    };
    let fallback_owner = RectPx::new(
        base.layout.menubar_pos_px.0,
        base.layout.menubar_pos_px.1,
        base.layout.menubar_pos_px.0 + base.layout.menubar_size_px.0 as i32,
        base.layout.menubar_pos_px.1 + base.layout.menubar_size_px.1 as i32,
    );
    let fallback_trigger_rects_px = trigger_local_rects_dip
        .iter()
        .map(|&r| local_dip_rect_to_screen_px(fallback_owner, r, base.scale))
        .collect();

    PopoverDismissTarget {
        popover_hwnd: base.popover_hwnd,
        fallback_popover_rect_px: base.fallback_popover_rect_px,
        extra_popover_rects_px: Vec::new(),
        trigger_owner_hwnd: base.trigger_owner_hwnd,
        trigger_local_rects_dip,
        fallback_trigger_rects_px,
    }
}

fn build_dock_dismiss_target(base: DismissTargetBase) -> PopoverDismissTarget {
    // Dock context menu: protect the clicked Dock icon (including upward fisheye headroom) so
    // right-clicking the same icon toggles off cleanly and left-clicking it activates the app
    // without an outside-click dismiss race. Convert monitor-relative `anchor_x_dip` back into
    // Dock-window-local DIPs by subtracting `layout.dock_offset_x_dip()`.
    let dock_offset_x = base.layout.dock_offset_x_dip();
    let dock_win_h = base.layout.dock_size_dip.1.max(1.0);
    let metrics = base.layout.dock_scale_metrics();
    let trigger_local_rects_dip = match base.anchor {
        PopoverAnchor::AboveDock { anchor_x_dip, .. } if anchor_x_dip.is_finite() => {
            let local_x = (anchor_x_dip - dock_offset_x).max(0.0);
            let eff = metrics.effective_icon_dip;
            let icon_half_w = (eff * (34.0 / 44.0)).max(20.0);
            let headroom = (26.0 * (eff / 44.0)).max(16.0);
            let pill_top_y = (dock_win_h
                - DOCK_BOTTOM_MARGIN_DIP
                - metrics.pill_height_dip
                - headroom)
                .max(0.0);
            vec![[
                (local_x - icon_half_w).max(0.0),
                pill_top_y,
                icon_half_w * 2.0,
                (dock_win_h - pill_top_y).max(1.0),
            ]]
        }
        _ => Vec::new(),
    };
    let fallback_owner = RectPx::new(
        base.layout.dock_pos_px.0,
        base.layout.dock_pos_px.1,
        base.layout.dock_pos_px.0 + base.layout.dock_size_px.0 as i32,
        base.layout.dock_pos_px.1 + base.layout.dock_size_px.1 as i32,
    );
    let fallback_trigger_rects_px = trigger_local_rects_dip
        .iter()
        .map(|&r| local_dip_rect_to_screen_px(fallback_owner, r, base.scale))
        .collect();

    PopoverDismissTarget {
        popover_hwnd: base.popover_hwnd,
        fallback_popover_rect_px: base.fallback_popover_rect_px,
        extra_popover_rects_px: Vec::new(),
        trigger_owner_hwnd: base.trigger_owner_hwnd,
        trigger_local_rects_dip,
        fallback_trigger_rects_px,
    }
}

/// Builds a live [`PopoverDismissTarget`] referencing `popover_hwnd` (`GetWindowRect`) and the
/// active trigger button's physical screen rect(s) derived from `GetWindowRect(trigger_owner_hwnd)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_popover_dismiss_target(
    popover_hwnd: isize,
    fallback_popover_rect_px: RectPx,
    source: &ActivePopoverSource,
    anchor: PopoverAnchor,
    trigger_owner_hwnd: isize,
    trigger_monitor_id: isize,
    layout: ShellWindowLayout,
    dpi_scale: f32,
) -> PopoverDismissTarget {
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let base = DismissTargetBase {
        popover_hwnd,
        fallback_popover_rect_px,
        anchor,
        trigger_owner_hwnd,
        layout,
        scale,
    };

    if let Some(kind) = source.menubar_trigger_kind() {
        build_menubar_dismiss_target(base, kind, trigger_monitor_id)
    } else {
        build_dock_dismiss_target(base)
    }
}

fn build_outside_click_guard(
    target: PopoverDismissTarget,
    expected_gen: u64,
    paused: bool,
    runtime: &Arc<ShellRuntime>,
    self_arc: &Arc<Mutex<PopoverController>>,
) -> Result<OutsideClickDismissGuard, String> {
    let self_weak = Arc::downgrade(self_arc);
    let runtime_clone = Arc::clone(runtime);
    let rt_alt = Arc::clone(runtime);
    let rearm_target = target.clone();
    let on_dismiss = Arc::new(move || {
        let weak_ui = self_weak.clone();
        let rt_ui = Arc::clone(&runtime_clone);
        let target_ui = rearm_target.clone();
        let escape_pressed =
            unsafe { ((GetAsyncKeyState(i32::from(VK_ESCAPE.0)) as u16) & 0x8000) != 0 };
        runtime_clone.popover_handle.update(move |state, tx| {
            let matches_gen = weak_ui
                .upgrade()
                .and_then(|ctrl_arc| {
                    ctrl_arc
                        .lock()
                        .ok()
                        .map(|ctrl| ctrl.dismiss_generation == expected_gen)
                })
                .unwrap_or(false);
            if !matches_gen {
                return;
            }
            // Layered Escape: if Control Center has an inline Wi-Fi password input or
            // iOS floating sheet open, dismiss ONLY that inner sheet first and re-arm
            // the guard so clicking outside or pressing Escape again closes Control Center.
            if escape_pressed && state.handle_escape_key(Some(tx)) {
                if let Some(ctrl_arc) = weak_ui.upgrade()
                    && let Ok(mut ctrl) = ctrl_arc.lock()
                    && ctrl.dismiss_generation == expected_gen
                {
                    ctrl.rearm_dismiss_guard(&rt_ui, &ctrl_arc, target_ui);
                }
                return;
            }
            // If a menu item was already clicked and is mid-confirm-flash, flush and
            // execute it cleanly (lock-free w.r.t. `ctrl_arc`) instead of dropping it.
            if state.flush_confirm_flash_action() {
                return;
            }
            if let Some(ctrl_arc) = weak_ui.upgrade()
                && let Ok(mut ctrl) = ctrl_arc.lock()
                && ctrl.dismiss_generation == expected_gen
            {
                ctrl.close_with_state(state, &rt_ui);
            }
        });
    });
    let dismiss_options = OutsideClickDismissOptions {
        dismiss_on_escape: true,
        initially_paused: paused,
        on_alt_changed: Some(Arc::new(move |alt_down| {
            rt_alt.set_option_alt_held(alt_down);
        })),
    };
    let guard = OutsideClickDismissGuard::start_with_callbacks(
        target,
        dismiss_options,
        on_dismiss,
    )
    .map_err(|e| e.to_string())?;
    guard.set_paused(paused);
    Ok(guard)
}

impl PopoverController {
    /// Synchronizes `OutsideClickDismissGuard` pause state so MenuBar press/drag states pause
    /// outside-click dismissal while settled MenuBar popovers (`StickyOpen`), `AboutPc`, and Dock
    /// context menus allow immediate outside-click & Escape dismissal.
    pub(crate) fn sync_dismiss_guard_paused(&self, runtime: &ShellRuntime) {
        if let Some(guard) = self.dismiss_guard.as_ref() {
            guard.set_paused(self.should_pause_dismiss_guard(runtime));
        }
    }

    pub(crate) fn resume_dismiss_guard_after_sheet(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<PopoverController>>,
    ) {
        self.sync_dismiss_guard_paused(runtime);
        let needs_rearm = self.dismiss_guard.as_ref().is_none_or(|g| g.is_dismissed());
        if needs_rearm && let Some(target) = self.active_dismiss_target.clone() {
            self.rearm_dismiss_guard(runtime, self_arc, target);
        }
    }

    pub(super) fn should_pause_dismiss_guard(&self, runtime: &ShellRuntime) -> bool {
        if self.pause_dismiss_guard_override
            || runtime.is_screenshot_yield_active()
            || runtime.menu_session_active_drag().is_some()
        {
            return true;
        }
        match self.active_source {
            Some(ActivePopoverSource::MenuBar(_)) => !runtime.is_outside_dismiss_allowed(),
            Some(
                ActivePopoverSource::DockApp(_)
                | ActivePopoverSource::DockWindowFan(_)
                | ActivePopoverSource::DockAppsLauncherMenu
                | ActivePopoverSource::DockDownloadsStack
                | ActivePopoverSource::DockDownloadsStackMenu
                | ActivePopoverSource::DockRecycleBin
                | ActivePopoverSource::DockSettings
                | ActivePopoverSource::AboutPc
                | ActivePopoverSource::TrayTooltip(_)
                | ActivePopoverSource::WidgetGallery
                | ActivePopoverSource::WidgetStackEditor(_)
                | ActivePopoverSource::WidgetInspector(_)
                | ActivePopoverSource::WidgetCardMenu(_)
                | ActivePopoverSource::WidgetSettings(_),
            )
            | None => false,
        }
    }

    pub(crate) fn rearm_dismiss_guard(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<PopoverController>>,
        dismiss_target: PopoverDismissTarget,
    ) {
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        let expected_gen = self.dismiss_generation;
        let effective_target = self
            .active_dismiss_target
            .clone()
            .unwrap_or(dismiss_target);
        let paused = self.should_pause_dismiss_guard(runtime);
        if let Ok(guard) =
            build_outside_click_guard(effective_target, expected_gen, paused, runtime, self_arc)
        {
            self.dismiss_guard = Some(guard);
        }
    }

    pub(super) fn install_or_update_dismiss_guard(
        &mut self,
        needs_dismiss_guard: bool,
        dismiss_target: PopoverDismissTarget,
        expected_gen: u64,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<PopoverController>>,
    ) {
        if !needs_dismiss_guard {
            self.dismiss_guard = None;
            return;
        }
        if let Some(guard) = self.dismiss_guard.as_ref()
            && !guard.is_dismissed()
        {
            guard.update_target(dismiss_target);
            self.sync_dismiss_guard_paused(runtime);
            return;
        }
        let paused = self.should_pause_dismiss_guard(runtime);
        match build_outside_click_guard(dismiss_target, expected_gen, paused, runtime, self_arc) {
            Ok(guard) => self.dismiss_guard = Some(guard),
            Err(err) => {
                eprintln!("[shell-app] OutsideClickDismissGuard::start_with_callbacks failed: {err}")
            }
        }
    }
}
