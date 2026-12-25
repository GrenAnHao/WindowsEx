use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::thread;

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, ClickThroughSubclass, DisplayChangeKind, DockDragCaptureCancelReason,
    DockSurfaceEvent, DockSurfaceEventHook, HostBackdropController, get_hwnd_dpi_scale,
    register_tracked_dock_hwnd, set_drag_accept_files,
};
use shell_ui::{
    DockDragOutcome, compute_dock_pill_bounds_for_layout_with_metrics, is_virtual_apps_launcher_id,
};
use shell_win32::{
    DropTargetEvent, DropTargetHandler, DropZoneEffect, OleDropTargetGuard, open_files_with_target,
    recycle_files,
};

use crate::layout::ShellWindowLayout;
use crate::popovers::{
    PopoverController, open_dock_app_context_menu, open_dock_settings_menu,
    open_downloads_stack_context_menu, open_recycle_bin_context_menu,
};
use crate::state::{DockSlotHit, ShellRuntime, should_trigger_drop_launch_bounce};

use super::reposition::{flush_pending_dock_reposition_unlocked, is_escape_key_down};
use super::state::DockCompositorState;
use super::vsync_bridge::{
    DOCK_POLL_PUMPED_SINCE_ANIM_TICK, DOCK_VSYNC_HANDLES, DOCK_VSYNC_HWND,
    DOCK_VSYNC_NEEDS_HIT_SYNC, DockVSyncUiHandles, publish_dock_vsync_dpi,
};

fn handle_dock_pointer_up(
    rt: &Arc<ShellRuntime>,
    client_x_dip: f32,
    client_y_dip: f32,
    dragged: bool,
) {
    let was_drag_active = rt.is_dock_drag_active();
    if was_drag_active || dragged {
        rt.clear_dock_press_snapshot();
    } else {
        // Keep the `PointerDown` foreground snapshot alive across `DefSubclassProc`
        // -> Rune `on_press_tx` -> `execute_dock_app_click`, while stamping release
        // time so orphaned off-icon releases expire cleanly.
        rt.mark_dock_press_released();
    }
    if was_drag_active {
        rt.set_dock_drag_click_suppressed(true);
    }
    let rt_up = Arc::clone(rt);
    rt.dock_handle.update_if(move |state, _| {
        let mut changed = false;
        if state.drag_drop_hover_index.is_some() {
            state.set_drag_drop_hover_index(None);
            changed = true;
        }
        if state.is_drag_pending_or_active() {
            if state.is_dragging() {
                let _ = state.on_pointer_move_drag(client_x_dip, client_y_dip);
            }
            let outcome = state.on_pointer_up_drag();
            if outcome != DockDragOutcome::NotDragged {
                rt_up.clear_dock_press_snapshot();
                rt_up.set_dock_drag_click_suppressed(true);
                changed = true;
            }
            rt_up.sync_dock_live_hit_snapshot(state);
        }
        changed
    });
    if was_drag_active {
        rt.wake_dock_surface();
    }
}

fn handle_dock_long_press(
    rt: &Arc<ShellRuntime>,
    pop_hook: &Weak<Mutex<PopoverController>>,
    client_x_dip: f32,
    client_y_dip: f32,
) {
    if rt.is_dock_drag_active() {
        return;
    }
    let Some(pop_arc) = pop_hook.upgrade() else {
        return;
    };
    let rt_lp = Arc::clone(rt);
    rt.dock_handle.update(move |state, _| {
        if state.is_dragging() {
            return;
        }
        if let Some(app_id) = state
            .hit_test_app_id_dip(client_x_dip, client_y_dip)
            .map(str::to_owned)
            && let Some(slot_idx) = state.find_live_app_index(&app_id)
        {
            let anchor_x_dip = state.slot_anchor_x_dip(slot_idx);
            rt_lp.clear_dock_press_snapshot();
            rt_lp.set_dock_long_press_consumed(true);
            open_dock_app_context_menu(&app_id, anchor_x_dip, &rt_lp, &pop_arc);
        } else if let Some(dl_idx) = state.downloads_stack_slot_index()
            && state.hit_test_slot_dip(client_x_dip, client_y_dip) == Some(dl_idx)
        {
            let anchor_x_dip = state.slot_anchor_x_dip(dl_idx);
            rt_lp.clear_dock_press_snapshot();
            rt_lp.set_dock_long_press_consumed(true);
            open_downloads_stack_context_menu(anchor_x_dip, &rt_lp, &pop_arc);
        } else if state.hit_test_slot_dip(client_x_dip, client_y_dip)
            == Some(state.recycle_bin_slot_index())
        {
            let anchor_x_dip = state.slot_anchor_x_dip(state.recycle_bin_slot_index());
            rt_lp.clear_dock_press_snapshot();
            rt_lp.set_dock_long_press_consumed(true);
            open_recycle_bin_context_menu(anchor_x_dip, &rt_lp, &pop_arc);
        } else {
            let rest = state.current_resting_bounds();
            let inside_pill = client_x_dip >= rest.x
                && client_x_dip <= rest.x + rest.width
                && client_y_dip >= rest.y
                && client_y_dip <= rest.y + rest.height;
            if inside_pill && state.hit_test_slot_dip(client_x_dip, client_y_dip).is_none() {
                rt_lp.clear_dock_press_snapshot();
                rt_lp.set_dock_long_press_consumed(true);
                open_dock_settings_menu(client_x_dip, &rt_lp, &pop_arc);
            }
        }
    });
}

fn handle_dock_drop_files(
    rt: &Arc<ShellRuntime>,
    cx_dip: f32,
    cy_dip: f32,
    paths: Vec<PathBuf>,
) {
    if paths.is_empty() {
        return;
    }
    let rt_drop = Arc::clone(rt);
    rt.dock_handle.update(move |state, _| {
        state.set_drag_drop_hover_index(None);
        if let Some(app_id) = state.hit_test_app_id_dip(cx_dip, cy_dip).map(str::to_owned)
            && !is_virtual_apps_launcher_id(&app_id)
            && let Some(entry) = rt_drop.find_dock_entry_by_app_id(&app_id)
        {
            if should_trigger_drop_launch_bounce(
                entry.is_running,
                rt_drop.effective_reduce_motion(),
            ) && let Some(slot_idx) = state.find_live_app_index(&entry.app_id)
            {
                rt_drop.mark_app_launch_bouncing(&entry.app_id, true);
                state.trigger_launch_bounce(slot_idx);
            }
            let target_path = entry
                .launch_path
                .filter(|p| p.exists())
                .or(entry.exe_path);
            let aumid = (!entry.app_id.is_empty()).then_some(entry.app_id);
            thread::spawn(move || {
                if let Err(err) =
                    open_files_with_target(target_path.as_deref(), aumid.as_deref(), &paths)
                {
                    eprintln!("[shell-app] open_files_with_target failed: {err}");
                }
            });
        } else if state.hit_test_slot_dip(cx_dip, cy_dip)
            == Some(state.recycle_bin_slot_index())
        {
            let rt_recycle = Arc::clone(&rt_drop);
            thread::spawn(move || {
                if let Err(err) = recycle_files(&paths) {
                    eprintln!("[shell-app] recycle_files failed: {err}");
                }
                rt_recycle.refresh_recycle_bin_with_followup();
            });
        }
    });
}

fn build_dock_surface_event_hook(
    rt_hook: Option<Weak<ShellRuntime>>,
    pop_hook: Weak<Mutex<PopoverController>>,
) -> DockSurfaceEventHook {
    Arc::new(move |ev| {
        let Some(rt) = rt_hook.as_ref().and_then(Weak::upgrade) else {
            return;
        };
        match ev {
            DockSurfaceEvent::PointerDown {
                client_x_dip,
                client_y_dip,
                ..
            } => {
                // Snapshot foreground window/app ownership at the exact `WM_LBUTTONDOWN`
                // instant BEFORE any Rune/UI work so `WM_LBUTTONUP` click dispatch decides
                // minimize vs. activate strictly from press-time focus (immune to focus drift).
                rt.capture_dock_press_snapshot(client_x_dip, client_y_dip);
                rt.dismiss_window_fan_visit();
                rt.set_dock_long_press_consumed(false);
                rt.set_dock_drag_click_suppressed(false);
                rt.dock_handle.update(move |state, _| {
                    state.on_pointer_down_drag(client_x_dip, client_y_dip);
                });
                rt.wake_dock_surface();
            }
            DockSurfaceEvent::PointerMove {
                client_x_dip,
                client_y_dip,
                modifiers,
                ..
            } => {
                if modifiers.left_button {
                    if rt.is_dock_drag_active() && is_escape_key_down() {
                        rt.cancel_active_dock_drag();
                        return;
                    }
                    let rt_move = Arc::clone(&rt);
                    rt.dock_handle.update_if(move |state, _| {
                        if state.is_drag_pending_or_active() {
                            let active = state.on_pointer_move_drag(client_x_dip, client_y_dip);
                            if active {
                                if state.drag_drop_hover_index.is_some() {
                                    state.set_drag_drop_hover_index(None);
                                }
                                rt_move.sync_dock_live_hit_snapshot(state);
                            }
                            active
                        } else {
                            false
                        }
                    });
                }
            }
            DockSurfaceEvent::PointerUp {
                client_x_dip,
                client_y_dip,
                dragged,
                ..
            } => handle_dock_pointer_up(&rt, client_x_dip, client_y_dip, dragged),
            DockSurfaceEvent::PointerLeave => {
                rt.dock_handle.update(|state, _| {
                    state.on_pointer_leave();
                });
                rt.dock_handle.wake();
            }
            DockSurfaceEvent::AnimTick => {
                // Spring integration and live cursor sampling run strictly once per display
                // frame in `shell_dock_poll`; only refresh slot hit snapshots when slots are
                // entering/leaving or sliding during drag, and only wake as a stall watchdog.
                if DOCK_VSYNC_NEEDS_HIT_SYNC.load(Ordering::Acquire) {
                    let rt_tick = Arc::clone(&rt);
                    rt.dock_handle.update_if(move |state, _| {
                        if state.has_active_presence_transitions() || state.has_active_drag_slide() {
                            rt_tick.sync_dock_live_hit_snapshot(state);
                        }
                        false
                    });
                }
                if !DOCK_POLL_PUMPED_SINCE_ANIM_TICK.swap(false, Ordering::AcqRel) {
                    rt.dock_handle.wake();
                }
            }
            DockSurfaceEvent::StateUpdated => {
                flush_pending_dock_reposition_unlocked(&rt);
                rt.dock_handle.wake();
            }
            DockSurfaceEvent::LongPress {
                client_x_dip,
                client_y_dip,
                ..
            } => handle_dock_long_press(&rt, &pop_hook, client_x_dip, client_y_dip),
            DockSurfaceEvent::DropFiles(drop_ev) => {
                handle_dock_drop_files(&rt, drop_ev.client_x_dip, drop_ev.client_y_dip, drop_ev.paths);
            }
        }
    })
}

fn resolve_dock_drop_zone_effect(rt: &ShellRuntime, cx_dip: f32, cy_dip: f32) -> DropZoneEffect {
    match rt.hit_test_dock_slot_dip(cx_dip, cy_dip) {
        Some(DockSlotHit::App { ref entry, .. })
            if !is_virtual_apps_launcher_id(&entry.app_id) =>
        {
            DropZoneEffect::OpenApp
        }
        Some(DockSlotHit::RecycleBin { .. }) => DropZoneEffect::RecycleBin,
        _ => DropZoneEffect::None,
    }
}

fn handle_ole_drop_files(
    rt: &Arc<ShellRuntime>,
    hwnd: isize,
    client_x_px: i32,
    client_y_px: i32,
    files: Vec<PathBuf>,
) -> DropZoneEffect {
    if files.is_empty() {
        rt.dock_handle.update_if(|state, _| {
            if state.drag_drop_hover_index.is_some() {
                state.set_drag_drop_hover_index(None);
                true
            } else {
                false
            }
        });
        rt.wake_dock_surface();
        return DropZoneEffect::None;
    }
    let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
    let cx_dip = client_x_px as f32 / scale;
    let cy_dip = client_y_px as f32 / scale;
    let effect = resolve_dock_drop_zone_effect(rt, cx_dip, cy_dip);
    let rt_drop = Arc::clone(rt);
    rt.dock_handle.update(move |state, _| {
        if state.drag_drop_hover_index.is_some() {
            state.set_drag_drop_hover_index(None);
        }
        if let Some(app_id) = state.hit_test_app_id_dip(cx_dip, cy_dip).map(str::to_owned)
            && let Some(entry) = rt_drop.find_dock_entry_by_app_id(&app_id)
        {
            if should_trigger_drop_launch_bounce(
                entry.is_running,
                rt_drop.effective_reduce_motion(),
            ) && let Some(slot_index) = state.find_live_app_index(&entry.app_id)
            {
                rt_drop.mark_app_launch_bouncing(&entry.app_id, true);
                state.trigger_launch_bounce(slot_index);
            }
            let target_path = entry
                .launch_path
                .filter(|p| p.exists())
                .or(entry.exe_path);
            let aumid = (!entry.app_id.is_empty()).then_some(entry.app_id);
            thread::spawn(move || {
                if let Err(err) =
                    open_files_with_target(target_path.as_deref(), aumid.as_deref(), &files)
                {
                    eprintln!("[shell-app] OLE open_files_with_target failed: {err}");
                }
            });
        } else if state.hit_test_slot_dip(cx_dip, cy_dip)
            == Some(state.recycle_bin_slot_index())
        {
            let rt_recycle = Arc::clone(&rt_drop);
            thread::spawn(move || {
                if let Err(err) = recycle_files(&files) {
                    eprintln!("[shell-app] OLE recycle_files failed: {err}");
                }
                rt_recycle.refresh_recycle_bin_with_followup();
            });
        }
    });
    rt.wake_dock_surface();
    effect
}

fn build_dock_ole_drop_handler(hwnd: isize, rt_weak: Weak<ShellRuntime>) -> DropTargetHandler {
    Arc::new(move |ev| {
        let Some(rt) = rt_weak.upgrade() else {
            return DropZoneEffect::None;
        };
        match ev {
            DropTargetEvent::DragEnter {
                client_x_px,
                client_y_px,
            }
            | DropTargetEvent::DragOver {
                client_x_px,
                client_y_px,
            } => {
                let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                let cx_dip = client_x_px as f32 / scale;
                let cy_dip = client_y_px as f32 / scale;
                let effect = resolve_dock_drop_zone_effect(&rt, cx_dip, cy_dip);
                rt.dock_handle.update_if(move |state, _| {
                    let target_idx = state
                        .hit_test_slot_dip(cx_dip, cy_dip)
                        .filter(|&idx| state.accepts_file_drop_at_slot(idx));
                    if state.drag_drop_hover_index != target_idx {
                        state.set_drag_drop_hover_index(target_idx);
                        true
                    } else {
                        false
                    }
                });
                rt.wake_dock_surface();
                effect
            }
            DropTargetEvent::DragLeave => {
                rt.dock_handle.update_if(|state, _| {
                    if state.drag_drop_hover_index.is_some() {
                        state.set_drag_drop_hover_index(None);
                        true
                    } else {
                        false
                    }
                });
                rt.wake_dock_surface();
                DropZoneEffect::None
            }
            DropTargetEvent::Drop {
                client_x_px,
                client_y_px,
                files,
            } => handle_ole_drop_files(&rt, hwnd, client_x_px, client_y_px, files),
        }
    })
}

impl DockCompositorState {
    fn install_dock_subclass(
        &mut self,
        hwnd: isize,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let dock_event_hook =
            build_dock_surface_event_hook(self.runtime.clone(), Arc::downgrade(popovers));
        match ClickThroughSubclass::install_with_events(
            hwnd,
            self.hit_regions.clone(),
            true,
            Some(dock_event_hook),
        ) {
            Ok(sub) => {
                sub.set_cached_dpi_scale(self.dpi_scale);
                sub.set_vsync_hover_sampling(true);
                let dirty_handle = sub.pointer_dirty_handle();
                let hovered_handle = sub.dock_hovered_handle();
                let hit_regions_handle = self.hit_regions.clone();
                DOCK_VSYNC_HANDLES.with(|cell| {
                    *cell.borrow_mut() = Some(DockVSyncUiHandles {
                        pointer_dirty: dirty_handle,
                        dock_hovered: hovered_handle,
                        raw_mouse_is_absolute: shell_compositor::raw_mouse_is_absolute_handle(),
                        hit_regions: hit_regions_handle,
                        last_hit_rect_px: None,
                    });
                });
                let capture_handle = sub.drag_capture_handle();
                if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
                    rt.set_dock_drag_capture_handle(Some(capture_handle));
                }
                let rt_cancel = self.runtime.clone();
                sub.set_drag_cancel_hook(Some(Arc::new(
                    move |_reason: DockDragCaptureCancelReason| {
                        if let Some(rt) = rt_cancel.as_ref().and_then(Weak::upgrade) {
                            rt.clear_dock_press_snapshot();
                            rt.set_dock_drag_active(false);
                            rt.set_dock_drag_click_suppressed(false);
                            let rt_ui = Arc::clone(&rt);
                            rt.dock_handle.update(move |state, _| {
                                state.cancel_drag();
                                rt_ui.sync_dock_live_hit_snapshot(state);
                            });
                            rt.wake_dock_surface();
                        }
                    },
                )));
                let rt_disp = self.runtime.clone();
                sub.set_display_change_hook(Some(Arc::new(move |kind: DisplayChangeKind| {
                    if kind != DisplayChangeKind::SettingChangeWorkArea
                        && let Some(rt) = rt_disp.as_ref().and_then(Weak::upgrade)
                    {
                        rt.mark_display_dirty();
                        rt.schedule_multi_monitor_reconcile();
                    }
                })));
                self.pending_dpi_slot = Some(sub.pending_dpi_slot());
                self.subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] Dock ClickThroughSubclass failed: {err}"),
        }
    }

    fn install_dock_ole_drop_target(&mut self, hwnd: isize) {
        // In live mode, disable legacy WM_DROPFILES right BEFORE registering our OLE IDropTarget so
        // per-slot COPY (App) / MOVE (Trash) / NONE feedback works without DRAGDROP conflicts.
        let is_headless_mode = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|rt| rt.is_headless);
        if !is_headless_mode && let Some(rt_weak) = self.runtime.clone() {
            let _ = set_drag_accept_files(hwnd, false);
            let handler = build_dock_ole_drop_handler(hwnd, rt_weak);
            match OleDropTargetGuard::register(hwnd, handler) {
                Ok(guard) => self.ole_drop_guard = Some(guard),
                Err(err) => {
                    eprintln!(
                        "[shell-app] OleDropTargetGuard::register failed (restoring WM_DROPFILES): {err}"
                    );
                    let _ = set_drag_accept_files(hwnd, true);
                }
            }
        }
    }

    fn attach_dock_host_backdrop(&mut self, hwnd: isize, layout: ShellWindowLayout) {
        // Attach DirectComposition HostBackdrop (`BackdropStyle::dock_and_menubar()`) underneath UI
        // and lock its root ContainerVisual clip strictly to `[0, w] x [0, h]` (0 px below bottom).
        let init_style = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|rt| rt.resolved_backdrop_style(BackdropStyle::dock_and_menubar()))
            .unwrap_or_else(BackdropStyle::dock_and_menubar);
        match HostBackdropController::attach_with_style(hwnd, init_style) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Dock HostBackdrop fell back to raw HostBackdropBrush (no D2D1 effect)"
                    );
                }
                let _ = controller.set_bounds_clip_px(
                    self.window_size_px.0 as f32,
                    self.window_size_px.1 as f32,
                );
                self.applied_backdrop_style = Some(init_style);
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Dock HostBackdropController failed: {err}"),
        }

        let initial_bounds = self.latest_bounds.unwrap_or_else(|| {
            let app_count = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .and_then(|rt| rt.dock_entries.read().ok().map(|g| g.len()))
                .unwrap_or(4);
            let metrics = layout.dock_scale_metrics();
            compute_dock_pill_bounds_for_layout_with_metrics(
                layout.dock_size_dip.0,
                layout.dock_size_dip.1,
                app_count,
                &layout.dock_layout_config,
                &metrics,
            )
        });
        self.apply_bounds(initial_bounds);
    }

    pub(crate) fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        layout: ShellWindowLayout,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        register_tracked_dock_hwnd(hwnd);
        let (pos_x, pos_y, w_px, h_px) = layout.dock_hwnd_target_rect_px().unwrap_or((
            layout.dock_pos_px.0,
            layout.dock_pos_px.1,
            layout.dock_size_px.0 as i32,
            layout.dock_size_px.1 as i32,
        ));
        self.window_pos_px = (pos_x, pos_y);
        self.window_size_px = (w_px, h_px);
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            rt.publish_dock_window_pos((pos_x, pos_y));
            self.hit_regions = rt.dock_hit_regions.clone();
        }
        // NOTE: `configure_shell_overlay_window` and initial atomic `SetWindowPos` were already
        // executed OUTSIDE `Mutex<DockCompositorState>` by `prepare_dock_hwnd_unlocked`.
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        DOCK_VSYNC_HWND.store(hwnd, Ordering::Release);
        publish_dock_vsync_dpi(self.dpi_scale);
        self.sync_vsync_hidden_flag();

        // Install zero-lag WM_NCHITTEST air click-through + 450ms LongPress + 8ms AnimTick +
        // PointerLeave + StateUpdated + File Drop subclass.
        self.install_dock_subclass(hwnd, popovers);
        self.install_dock_ole_drop_target(hwnd);
        self.attach_dock_host_backdrop(hwnd, layout);
    }
}
