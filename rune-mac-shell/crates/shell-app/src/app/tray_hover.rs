//! Live MenuBar callback wiring, system-tray hover/click handoff, external flyout detection,
//! and WinEvent preemption worker.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use shell_ui::{
    MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_W_DIP, MenuBarCallbacks, TrayClickEvent,
    TrayReorderCommit,
};
use shell_win32::tray::{
    compute_tray_anchor_pt_phys, compute_tray_click_anchor_pt_phys, forward_tray_click_at_anchor,
};
use shell_win32::{
    ExternalTrayPopupDetector, HoverGeoContext, ScreenRectPx, TrayClickKind, TrayIconEntry,
    TrayStableKey, WINEVENT_SYSTEM_MENUPOPUPSTART, arm_tray_hover_popup_guard,
    cancel_previous_tray_menu_owner, dismiss_lingering_hover_popups_excluding,
    forward_tray_hover_leave, forward_tray_hover_move, forward_tray_hover_move_immediate,
    forward_tray_hover_open, get_cursor_pos_px, release_thread_tray_uia,
    resolve_tray_hover_owner_context, set_tray_hover_winevent_watch,
    snapshot_tray_top_level_windows, stabilize_tray_app_popups_excluding,
};

use crate::layout::ShellWindowLayout;
use crate::popovers::{
    PopoverController, PopoverMonitorContext, VolumeHudController, cursor_within_tray_icon,
    handle_menubar_hover_switch_on_monitor, handle_menubar_trigger_on_monitor,
    hard_hide_tray_tooltip_bubble, hide_menubar_network_hover_tooltip, hide_tray_tooltip_bubble,
    show_menubar_network_hover_tooltip_on_monitor, show_tray_tooltip_bubble_on_monitor,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::monotonic_now_ms;

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrayHoverWinEventSignal {
    pub(crate) generation: u64,
    pub(crate) event: u32,
}

#[derive(Clone)]
pub(crate) struct ActiveTrayHoverContext {
    pub(crate) entry: TrayIconEntry,
    pub(crate) stable_key: TrayStableKey,
    pub(crate) owner_pid: u32,
    pub(crate) owner_hwnd: isize,
    pub(crate) tree_pids: HashSet<u32>,
    pub(crate) supports_nin_popup: bool,
    pub(crate) baseline_hwnds: HashSet<isize>,
    pub(crate) baseline_ready: bool,
    pub(crate) menubar_rect_px: ScreenRectPx,
    pub(crate) icon_rect_px: ScreenRectPx,
    pub(crate) dpi_scale: f32,
    pub(crate) anchor_x_dip: f32,
    pub(crate) anchor_pt_phys: (i32, i32),
}

#[derive(Default)]
pub(crate) struct TrayHoverSessionState {
    pub(crate) active: Option<ActiveTrayHoverContext>,
    pub(crate) generation: u64,
    pub(crate) detector: ExternalTrayPopupDetector,
    pub(crate) suppressed_for_current_hover: bool,
    pub(crate) suppressed_by_click: bool,
    pub(crate) hover_open_sent: bool,
    pub(crate) hover_guard_armed: bool,
    pub(crate) leaving: bool,
    pub(crate) winevent_tx: Option<std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>>,
}

/// Immediately locks the active tray hover cycle on any MenuBar mouse button down
/// (`WM_LBUTTONDOWN` / `WM_LBUTTONDBLCLK` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN`), marks the
/// detector clicked (so click-opened menus never pollute `known_custom_flyout_icons`), syncs
/// `MenuBarState::on_tray_mouse_button_down()`, and `0 ms` hard-hides any visible tray tooltip.
pub(crate) fn lock_tray_hover_on_mouse_down(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        sess.detector.mark_clicked();
        if sess.active.is_some() {
            sess.suppressed_for_current_hover = true;
            sess.suppressed_by_click = true;
            sess.leaving = false;
            set_tray_hover_winevent_watch(0, 0, None);
        }
    }
    hard_hide_tray_tooltip_bubble(runtime, popovers);
    runtime.broadcast_to_all_menubars_if(|state| {
        let _ = state.on_tray_mouse_button_down();
        false
    });
}

/// Returns `true` strictly when `cursor_px` lies at or below `menubar_rect_px.bottom` AND inside
/// an active external tray popup rectangle (expanded by `margin_px` for downward seam traversal).
///
/// Enforcing `cursor_px.1 >= menubar_rect_px.bottom` ensures a flyout flush with the MenuBar
/// bottom edge (`popup.top == menubar.bottom`) never bleeds `margin_px` upward into the MenuBar
/// strip to suppress `NIN_POPUPCLOSE` during horizontal glides across the top bar.
#[inline]
pub(crate) fn is_cursor_inside_tray_popup_below_menubar(
    detector: &ExternalTrayPopupDetector,
    cursor_px: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    margin_px: i32,
) -> bool {
    cursor_px.1 >= menubar_rect_px.bottom
        && detector.is_cursor_inside_active_popup_with_margin(cursor_px, margin_px)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_tray_icon_rect_px(
    tray_id: &str,
    anchor_x_dip: f32,
    is_primary: bool,
    layout: ShellWindowLayout,
    scale: f32,
    menubar_rect_px: ScreenRectPx,
    local_rects: &RwLock<HashMap<String, ScreenRectPx>>,
    runtime: &ShellRuntime,
) -> ScreenRectPx {
    let stored = local_rects
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(tray_id)
        .copied()
        .or_else(|| {
            if is_primary {
                runtime
                    .tray_screen_rects
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .items
                    .get(tray_id)
                    .copied()
            } else {
                None
            }
        });
    stored.filter(|r| !r.is_empty()).unwrap_or_else(|| {
        let half_w = (MENUBAR_TRAY_ITEM_W_DIP * 0.5 * scale).round() as i32;
        let cx = layout.menubar_pos_px.0 + (anchor_x_dip * scale).round() as i32;
        ScreenRectPx::new(
            cx - half_w,
            menubar_rect_px.top,
            cx + half_w,
            menubar_rect_px.bottom,
        )
    })
}

pub(crate) fn ensure_tray_hover_winevent_worker(
    sess: &mut TrayHoverSessionState,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) -> std::sync::mpsc::SyncSender<TrayHoverWinEventSignal> {
    if let Some(ref tx) = sess.winevent_tx {
        return tx.clone();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<TrayHoverWinEventSignal>(64);
    let sess_weak = Arc::downgrade(hover_session);
    let rt_weak = Arc::downgrade(runtime);
    let pop_weak = Arc::downgrade(popovers);
    let _ = thread::Builder::new()
        .name("shell-tray-hover-winevent-preempt".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut latest = first;
                let mut saw_menu_popup_start = first.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                while let Ok(next) = rx.try_recv() {
                    if next.generation != latest.generation {
                        latest = next;
                        saw_menu_popup_start = next.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                    } else {
                        saw_menu_popup_start |= next.event == WINEVENT_SYSTEM_MENUPOPUPSTART;
                        latest = next;
                    }
                }
                let (Some(sess_arc), Some(rt), Some(pop)) =
                    (sess_weak.upgrade(), rt_weak.upgrade(), pop_weak.upgrade())
                else {
                    break;
                };
                handle_tray_hover_winevent_signal(
                    latest.generation,
                    saw_menu_popup_start,
                    &sess_arc,
                    &rt,
                    &pop,
                );
            }
        });
    sess.winevent_tx = Some(tx.clone());
    tx
}

pub(crate) fn handle_tray_hover_winevent_signal(
    signal_gen: u64,
    saw_menu_popup_start: bool,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let active_ctx = {
        let sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation != signal_gen || sess.suppressed_by_click {
            return;
        }
        match sess.active.as_ref() {
            Some(ctx) if ctx.baseline_ready => ctx.clone(),
            _ => return,
        }
    };

    let cursor_px = get_cursor_pos_px().unwrap_or(active_ctx.anchor_pt_phys);
    let current_windows = snapshot_tray_top_level_windows(
        active_ctx.owner_pid,
        active_ctx.owner_hwnd,
        &active_ctx.tree_pids,
    );
    let geo = HoverGeoContext {
        icon_rect_px: active_ctx.icon_rect_px,
        cursor_px,
        menubar_rect_px: active_ctx.menubar_rect_px,
        dpi_scale: active_ctx.dpi_scale,
    };

    let (triggered, is_known_flyout, should_arm_guard) = {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation != signal_gen || sess.suppressed_by_click {
            return;
        }
        let detected = sess.detector.evaluate(&current_windows, geo);
        let hit = detected.is_some() || saw_menu_popup_start;
        if !hit {
            return;
        }
        sess.suppressed_for_current_hover = true;
        let known = sess.detector.is_known_custom_flyout(&active_ctx.stable_key);
        let arm = detected.is_some() && !sess.hover_guard_armed;
        if arm {
            sess.hover_guard_armed = true;
        }
        (hit, known, arm)
    };

    if !triggered {
        return;
    }

    let rt_ui = Arc::clone(runtime);
    let pop_ui = Arc::clone(popovers);
    runtime.menubar_handle.update(move |_, _| {
        hard_hide_tray_tooltip_bubble(&rt_ui, &pop_ui);
    });
    let known_id = is_known_flyout.then(|| active_ctx.entry.id.clone());
    runtime.broadcast_to_all_menubars(move |state| {
        let _ = state.suppress_current_tray_tooltip_hover();
        if let Some(ref id) = known_id {
            state.mark_known_custom_flyout_id(id.clone(), true);
        }
    });

    if should_arm_guard {
        let popups = stabilize_tray_app_popups_excluding(
            &active_ctx.entry,
            Some(active_ctx.menubar_rect_px),
            false,
            false,
            &active_ctx.baseline_hwnds,
        );
        if !popups.is_empty() {
            arm_tray_hover_popup_guard(
                &active_ctx.entry,
                active_ctx.baseline_hwnds.clone(),
                popups,
                Some(active_ctx.menubar_rect_px),
                Some(active_ctx.icon_rect_px),
            );
            // Refresh detected popup rects after clamping below the top MenuBar so
            // `is_cursor_inside_active_popup_with_margin` tracks settled on-screen coordinates.
            let refreshed = snapshot_tray_top_level_windows(
                active_ctx.owner_pid,
                active_ctx.owner_hwnd,
                &active_ctx.tree_pids,
            );
            let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
            if sess.generation == signal_gen && !sess.suppressed_by_click {
                let _ = sess.detector.evaluate(&refreshed, geo);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
pub(crate) fn build_live_menubar_callbacks(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    drag_capture_cb: Arc<dyn Fn(bool) + Send + Sync>,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
) -> MenuBarCallbacks {
    let local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let rt_mb_trig = Arc::clone(&runtime);
    let pop_mb_trig = Arc::clone(&popovers);
    let sp_mb_trig = Arc::clone(&spotlight);
    let ctx_trig = Arc::clone(&monitor_ctx_provider);
    let on_popover_trigger = Arc::new(move |trigger| {
        let ctx = ctx_trig();
        rt_mb_trig.set_active_focus_monitor(ctx.monitor_id);
        // Any MenuBar interaction closes the menu the previous tray owner may still be showing.
        cancel_previous_tray_menu_owner();
        handle_menubar_trigger_on_monitor(trigger, Some(ctx), &rt_mb_trig, &pop_mb_trig, &sp_mb_trig);
    });

    let rt_mb_hover = Arc::clone(&runtime);
    let pop_mb_hover = Arc::clone(&popovers);
    let ctx_hover = Arc::clone(&monitor_ctx_provider);
    let on_popover_hover = Arc::new(move |trigger| {
        let ctx = ctx_hover();
        handle_menubar_hover_switch_on_monitor(trigger, Some(ctx), &rt_mb_hover, &pop_mb_hover);
    });

    let rt_hard_hide = Arc::clone(&runtime);
    let pop_hard_hide = Arc::clone(&popovers);
    let on_tray_tooltip_hard_hide = Arc::new(move || {
        hard_hide_tray_tooltip_bubble(&rt_hard_hide, &pop_hard_hide);
    });

    let rt_tray_move = Arc::clone(&runtime);
    let local_rects_move = Arc::clone(&local_tray_rects);
    let hover_session_move = Arc::clone(&hover_session);
    let ctx_tray_move = Arc::clone(&monitor_ctx_provider);
    let pop_tray_move = Arc::clone(&popovers);
    let on_tray_pointer_move = Arc::new(move |move_ev: Option<(&str, f32)>| {
        let ctx = ctx_tray_move();
        let layout = ctx.dock_layout;
        let scale = layout.scale.max(0.5) as f32;
        let menubar_rect_px = ScreenRectPx::new(
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
            layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
        );
        match move_ev {
            Some((tray_id, anchor_x_dip)) => {
                let pt_opt = get_cursor_pos_px();
                if anchor_x_dip > 0.0
                    && let Some(pt) = pt_opt
                    && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
                {
                    return;
                }
                let entry_opt = {
                    let guard = rt_tray_move
                        .tray_entries
                        .read()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.iter().find(|t| t.id == tray_id).cloned()
                };
                let Some(entry) = entry_opt else {
                    return;
                };
                let pt = pt_opt.unwrap_or((
                    layout.menubar_pos_px.0 + (anchor_x_dip * scale).round() as i32,
                    layout.menubar_pos_px.1 + (layout.menubar_size_px.1 as i32 / 2),
                ));
                let icon_rect_px = resolve_tray_icon_rect_px(
                    tray_id,
                    anchor_x_dip,
                    is_primary,
                    layout,
                    scale,
                    menubar_rect_px,
                    &local_rects_move,
                    &rt_tray_move,
                );
                let anchor_pt_phys =
                    compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px));

                #[allow(clippy::large_enum_variant)]
                enum MoveAction {
                    InIconMove { suppressed_by_click: bool },
                    EnterNew {
                        prev_opt: Option<Box<(ActiveTrayHoverContext, bool, bool, bool)>>,
                        cur_gen: u64,
                        stable_key: TrayStableKey,
                        already_known_flyout: bool,
                        win_tx: std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>,
                    },
                }

                let action = {
                    let mut sess_guard = hover_session_move
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let sess = &mut *sess_guard;
                    if let Some(ref mut active) = sess.active
                        && active.entry.id == entry.id
                    {
                        if sess.leaving {
                            sess.leaving = false;
                            sess.generation = sess.generation.wrapping_add(1);
                        }
                        active.menubar_rect_px = menubar_rect_px;
                        active.icon_rect_px = icon_rect_px;
                        active.dpi_scale = scale;
                        active.anchor_x_dip = anchor_x_dip;
                        active.anchor_pt_phys = anchor_pt_phys;
                        MoveAction::InIconMove {
                            suppressed_by_click: sess.suppressed_by_click,
                        }
                    } else {
                        let prev_hover_open_sent = sess.hover_open_sent;
                        let prev_had_popup = sess.detector.has_active_custom_popup();
                        let prev_menubar_bottom = sess
                            .active
                            .as_ref()
                            .map_or(menubar_rect_px.bottom, |a| a.menubar_rect_px.bottom);
                        let prev_cursor_in_popup = pt.1 >= prev_menubar_bottom
                            && sess.detector.is_cursor_inside_active_popup(pt);
                        let prev_opt = sess.active.take().map(|p| {
                            Box::new((
                                p,
                                prev_hover_open_sent,
                                prev_had_popup,
                                prev_cursor_in_popup,
                            ))
                        });
                        sess.detector.end_hover();
                        set_tray_hover_winevent_watch(0, 0, None);
                        sess.generation = sess.generation.wrapping_add(1);
                        let cur_gen = sess.generation;
                        sess.suppressed_for_current_hover = false;
                        sess.suppressed_by_click = false;
                        sess.hover_open_sent = false;
                        sess.hover_guard_armed = false;
                        sess.leaving = false;

                        let stable_key = entry.stable_key();
                        let already_known_flyout =
                            sess.detector.is_known_custom_flyout(&stable_key);
                        sess.active = Some(ActiveTrayHoverContext {
                            entry: entry.clone(),
                            stable_key: stable_key.clone(),
                            owner_pid: 0,
                            owner_hwnd: entry.hwnd,
                            tree_pids: HashSet::new(),
                            supports_nin_popup: entry.version >= 4 || entry.version == 0,
                            baseline_hwnds: HashSet::new(),
                            baseline_ready: false,
                            menubar_rect_px,
                            icon_rect_px,
                            dpi_scale: scale,
                            anchor_x_dip,
                            anchor_pt_phys,
                        });
                        let win_tx = ensure_tray_hover_winevent_worker(
                            sess,
                            &hover_session_move,
                            &rt_tray_move,
                            &pop_tray_move,
                        );
                        MoveAction::EnterNew {
                            prev_opt,
                            cur_gen,
                            stable_key,
                            already_known_flyout,
                            win_tx,
                        }
                    }
                };

                match action {
                    MoveAction::InIconMove { suppressed_by_click } => {
                        if !suppressed_by_click && entry.hwnd != 0 {
                            let _ = forward_tray_hover_move(&entry, pt);
                        }
                    }
                    MoveAction::EnterNew {
                        prev_opt,
                        cur_gen,
                        stable_key,
                        already_known_flyout,
                        win_tx,
                    } => {
                        if already_known_flyout {
                            let id_known = entry.id.clone();
                            rt_tray_move.broadcast_to_all_menubars(move |state| {
                                state.mark_known_custom_flyout_id(id_known.clone(), true);
                            });
                        }
                        let open_delay_ms = u64::from(
                            rt_tray_move
                                .current_motion_config()
                                .tunables
                                .tray_hover_open_ms
                                .max(40),
                        );
                        let entry_watch = entry.clone();
                        let sess_watch = Arc::clone(&hover_session_move);
                        let rt_watch = Arc::clone(&rt_tray_move);
                        let pop_watch = Arc::clone(&pop_tray_move);
                        thread::spawn(move || {
                            if let Some(prev_box) = prev_opt {
                                let (prev, prev_open_sent, prev_had_popup, prev_in_popup) =
                                    *prev_box;
                                if prev.entry.id != entry_watch.id {
                                    if prev_open_sent && prev.supports_nin_popup && !prev_in_popup {
                                        let _ = forward_tray_hover_leave(&prev.entry, pt);
                                    }
                                    if prev_had_popup && !prev_in_popup {
                                        dismiss_lingering_hover_popups_excluding(
                                            &prev.entry,
                                            &prev.baseline_hwnds,
                                        );
                                    }
                                }
                            }

                            let owner_ctx = resolve_tray_hover_owner_context(&entry_watch);
                            let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
                            let owner_hwnd =
                                owner_ctx.as_ref().map_or(entry_watch.hwnd, |c| c.owner_hwnd);
                            let tree_pids = owner_ctx
                                .as_ref()
                                .map(|c| c.tree_pids.clone())
                                .unwrap_or_default();
                            let supports_nin_popup = owner_ctx.as_ref().is_some_and(|c| {
                                c.effective_version >= 4
                                    || (c.effective_version == 0 && !c.version_verified)
                            });

                            let initial_windows =
                                snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
                            let baseline_hwnds: HashSet<isize> = initial_windows
                                .iter()
                                .filter(|w| w.hwnd != 0 && w.is_visible && w.cloaked == 0)
                                .map(|w| w.hwnd)
                                .collect();
                            let init_geo = HoverGeoContext {
                                icon_rect_px,
                                cursor_px: pt,
                                menubar_rect_px,
                                dpi_scale: scale,
                            };

                            let reentered_popup = {
                                let mut sess =
                                    sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != cur_gen || sess.suppressed_by_click {
                                    return;
                                }
                                sess.detector.begin_hover(
                                    stable_key,
                                    owner_pid,
                                    owner_hwnd,
                                    tree_pids,
                                    &initial_windows,
                                );
                                if let Some(ref mut active) = sess.active {
                                    active.owner_pid = owner_pid;
                                    active.owner_hwnd = owner_hwnd;
                                    active.tree_pids = owner_ctx
                                        .as_ref()
                                        .map(|c| c.tree_pids.clone())
                                        .unwrap_or_default();
                                    active.supports_nin_popup = supports_nin_popup;
                                    active.baseline_hwnds = baseline_hwnds;
                                    active.baseline_ready = true;
                                }
                                let hit = sess.detector.evaluate(&initial_windows, init_geo);
                                if hit.is_some() {
                                    sess.suppressed_for_current_hover = true;
                                }
                                // Register WinEvent watch strictly inside `sess_watch` lock under
                                // the verified `cur_gen` so a stale entry thread can never
                                // overwrite or clear a newer icon's watch.
                                if owner_pid != 0 || owner_hwnd != 0 {
                                    let tx_cb = win_tx;
                                    set_tray_hover_winevent_watch(
                                        owner_pid,
                                        owner_hwnd,
                                        Some(Arc::new(move |event, _pid, _hwnd| {
                                            let _ = tx_cb.try_send(TrayHoverWinEventSignal {
                                                generation: cur_gen,
                                                event,
                                            });
                                        })),
                                    );
                                }
                                hit.is_some()
                            };

                            if reentered_popup {
                                let rt_ui = Arc::clone(&rt_watch);
                                let pop_ui = Arc::clone(&pop_watch);
                                rt_watch.menubar_handle.update(move |_, _| {
                                    hard_hide_tray_tooltip_bubble(&rt_ui, &pop_ui);
                                });
                                rt_watch.broadcast_to_all_menubars(move |state| {
                                    let _ = state.suppress_current_tray_tooltip_hover();
                                });
                            }

                            let still_active_for_move = {
                                let sess = sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                sess.generation == cur_gen && !sess.suppressed_by_click
                            };
                            if !still_active_for_move {
                                return;
                            }

                            // `t = 0 ms`: immediately send unthrottled `WM_MOUSEMOVE`.
                            let _ = forward_tray_hover_move_immediate(&entry_watch, pt);

                            if !supports_nin_popup {
                                return;
                            }

                            // Precisely wait `motion_config.tray_hover_open_ms` (default 200 ms)
                            // before delivering `NIN_POPUPOPEN (0x0406)` for `uVersion >= 4`.
                            thread::sleep(Duration::from_millis(open_delay_ms));
                            let open_anchor_opt = {
                                let sess = sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != cur_gen
                                    || sess.suppressed_by_click
                                    || sess.hover_open_sent
                                    || sess.detector.has_active_custom_popup()
                                {
                                    None
                                } else {
                                    sess.active.as_ref().map(|a| {
                                        (
                                            a.anchor_pt_phys,
                                            a.anchor_x_dip,
                                            (a.menubar_rect_px.left, a.menubar_rect_px.top),
                                            a.dpi_scale,
                                        )
                                    })
                                }
                            };
                            let Some((
                                live_anchor_pt_phys,
                                live_anchor_x_dip,
                                live_menubar_pos,
                                live_scale,
                            )) = open_anchor_opt
                            else {
                                return;
                            };

                            let cur_pt = get_cursor_pos_px().unwrap_or(live_anchor_pt_phys);
                            if live_anchor_x_dip > 0.0
                                && !cursor_within_tray_icon(
                                    cur_pt,
                                    live_menubar_pos,
                                    live_scale,
                                    live_anchor_x_dip,
                                )
                            {
                                return;
                            }

                            let mark_sent = {
                                let mut sess =
                                    sess_watch.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation == cur_gen
                                    && !sess.suppressed_by_click
                                    && !sess.hover_open_sent
                                    && !sess.detector.has_active_custom_popup()
                                {
                                    sess.hover_open_sent = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            if mark_sent {
                                let _ = forward_tray_hover_open(
                                    &entry_watch,
                                    cur_pt,
                                    live_anchor_pt_phys,
                                );
                            }
                        });
                    }
                }
            }
            None => {
                let seam_grace_ms = u64::from(
                    rt_tray_move
                        .current_motion_config()
                        .tunables
                        .tray_hover_seam_grace_ms
                        .clamp(40, 150),
                );
                let leave_opt = {
                    let mut sess = hover_session_move
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if sess.suppressed_by_click {
                        // Never emit `NIN_POPUPCLOSE` or dismiss clicked menus; clear hover state
                        // cleanly so returning to this icon later starts a fresh session.
                        sess.active = None;
                        sess.leaving = false;
                        sess.suppressed_by_click = false;
                        sess.suppressed_for_current_hover = false;
                        sess.hover_open_sent = false;
                        sess.hover_guard_armed = false;
                        sess.generation = sess.generation.wrapping_add(1);
                        sess.detector.end_hover();
                        set_tray_hover_winevent_watch(0, 0, None);
                        None
                    } else if sess.leaving {
                        None
                    } else if let Some(active_ctx) = sess.active.clone() {
                        sess.leaving = true;
                        sess.generation = sess.generation.wrapping_add(1);
                        Some((active_ctx, sess.generation, sess.hover_open_sent))
                    } else {
                        None
                    }
                };
                if let Some((prev_ctx, leave_gen, initial_hover_open_sent)) = leave_opt {
                    let sess_leave = Arc::clone(&hover_session_move);
                    let rt_leave = Arc::clone(&rt_tray_move);
                    thread::spawn(move || {
                        let margin_px = (6.0 * prev_ctx.dpi_scale).round() as i32;
                        let mut known_synced = false;
                        let half_a = seam_grace_ms / 2;
                        let half_b = seam_grace_ms.saturating_sub(half_a);
                        for step_ms in [half_a, half_b] {
                            thread::sleep(Duration::from_millis(step_ms));
                            let still_leaving = {
                                let sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                sess.generation == leave_gen && !sess.suppressed_by_click
                            };
                            if !still_leaving {
                                return;
                            }
                            let _ = stabilize_tray_app_popups_excluding(
                                &prev_ctx.entry,
                                Some(prev_ctx.menubar_rect_px),
                                false,
                                false,
                                &prev_ctx.baseline_hwnds,
                            );
                            let live_wins = snapshot_tray_top_level_windows(
                                prev_ctx.owner_pid,
                                prev_ctx.owner_hwnd,
                                &prev_ctx.tree_pids,
                            );
                            let cur_pt = get_cursor_pos_px().unwrap_or((0, 0));
                            let geo = HoverGeoContext {
                                icon_rect_px: prev_ctx.icon_rect_px,
                                cursor_px: cur_pt,
                                menubar_rect_px: prev_ctx.menubar_rect_px,
                                dpi_scale: prev_ctx.dpi_scale,
                            };
                            let newly_known = {
                                let mut sess =
                                    sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != leave_gen || sess.suppressed_by_click {
                                    return;
                                }
                                let _ = sess.detector.evaluate(&live_wins, geo);
                                !known_synced
                                    && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key)
                            };
                            if newly_known {
                                known_synced = true;
                                let known_id = prev_ctx.entry.id.clone();
                                rt_leave.broadcast_to_all_menubars(move |state| {
                                    state.mark_known_custom_flyout_id(known_id.clone(), true);
                                });
                            }
                        }

                        for _ in 0..750 {
                            let cur_pt = get_cursor_pos_px().unwrap_or((0, 0));
                            let in_icon = prev_ctx.anchor_x_dip > 0.0
                                && cursor_within_tray_icon(
                                    cur_pt,
                                    (prev_ctx.menubar_rect_px.left, prev_ctx.menubar_rect_px.top),
                                    prev_ctx.dpi_scale,
                                    prev_ctx.anchor_x_dip,
                                );
                            let live_wins = snapshot_tray_top_level_windows(
                                prev_ctx.owner_pid,
                                prev_ctx.owner_hwnd,
                                &prev_ctx.tree_pids,
                            );
                            let geo = HoverGeoContext {
                                icon_rect_px: prev_ctx.icon_rect_px,
                                cursor_px: cur_pt,
                                menubar_rect_px: prev_ctx.menubar_rect_px,
                                dpi_scale: prev_ctx.dpi_scale,
                            };
                            let (newly_known, finalize) = {
                                let mut sess =
                                    sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                if sess.generation != leave_gen || sess.suppressed_by_click {
                                    return;
                                }
                                let _ = sess.detector.evaluate(&live_wins, geo);
                                let newly_known = !known_synced
                                    && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key);
                                let inside_popup = is_cursor_inside_tray_popup_below_menubar(
                                    &sess.detector,
                                    cur_pt,
                                    prev_ctx.menubar_rect_px,
                                    margin_px,
                                );
                                let done = if !in_icon && !inside_popup {
                                    let should_send_close = (sess.hover_open_sent
                                        || initial_hover_open_sent)
                                        && prev_ctx.supports_nin_popup;
                                    let had_popup = sess.detector.has_active_custom_popup();
                                    sess.active = None;
                                    sess.leaving = false;
                                    sess.suppressed_for_current_hover = false;
                                    sess.suppressed_by_click = false;
                                    sess.hover_open_sent = false;
                                    sess.hover_guard_armed = false;
                                    sess.detector.end_hover();
                                    set_tray_hover_winevent_watch(0, 0, None);
                                    Some((should_send_close, had_popup))
                                } else {
                                    if inside_popup {
                                        sess.suppressed_for_current_hover = true;
                                    }
                                    None
                                };
                                (newly_known, done)
                            };
                            if newly_known {
                                known_synced = true;
                                let known_id = prev_ctx.entry.id.clone();
                                rt_leave.broadcast_to_all_menubars(move |state| {
                                    state.mark_known_custom_flyout_id(known_id.clone(), true);
                                });
                            }

                            if let Some((should_send_close, had_popup)) = finalize {
                                if should_send_close {
                                    let _ = forward_tray_hover_leave(&prev_ctx.entry, cur_pt);
                                }
                                if had_popup {
                                    thread::sleep(Duration::from_millis(120));
                                    let allow_dismiss = {
                                        let sess =
                                            sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                                        sess.generation == leave_gen && !sess.suppressed_by_click
                                    };
                                    if allow_dismiss {
                                        dismiss_lingering_hover_popups_excluding(
                                            &prev_ctx.entry,
                                            &prev_ctx.baseline_hwnds,
                                        );
                                    }
                                }
                                return;
                            }

                            thread::sleep(Duration::from_millis(80));
                        }

                        let final_close = {
                            let mut sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                            if sess.generation == leave_gen && !sess.suppressed_by_click {
                                let should_send_close = (sess.hover_open_sent
                                    || initial_hover_open_sent)
                                    && prev_ctx.supports_nin_popup;
                                let had_popup = sess.detector.has_active_custom_popup();
                                sess.active = None;
                                sess.leaving = false;
                                sess.suppressed_for_current_hover = false;
                                sess.suppressed_by_click = false;
                                sess.hover_open_sent = false;
                                sess.hover_guard_armed = false;
                                sess.detector.end_hover();
                                set_tray_hover_winevent_watch(0, 0, None);
                                Some((should_send_close, had_popup))
                            } else {
                                None
                            }
                        };
                        if let Some((should_send_close, had_popup)) = final_close {
                            let pt = get_cursor_pos_px().unwrap_or((0, 0));
                            if should_send_close {
                                let _ = forward_tray_hover_leave(&prev_ctx.entry, pt);
                            }
                            if had_popup {
                                dismiss_lingering_hover_popups_excluding(
                                    &prev_ctx.entry,
                                    &prev_ctx.baseline_hwnds,
                                );
                            }
                        }
                    });
                }
            }
        }
    });

    let rt_tray_hover = Arc::clone(&runtime);
    let local_rects_hover = Arc::clone(&local_tray_rects);
    let pop_tray_hover = Arc::clone(&popovers);
    let hover_session_dwell = Arc::clone(&hover_session);
    let ctx_tray_hover = Arc::clone(&monitor_ctx_provider);
    let on_tray_hover = Arc::new(move |hover_ev: Option<(&str, &str, f32)>| match hover_ev {
        Some((tray_id, tooltip, anchor_x_dip)) => {
            let ctx = ctx_tray_hover();
            let layout = ctx.dock_layout;
            let scale = layout.scale.max(0.5) as f32;
            let pt_opt = get_cursor_pos_px();
            if let Some(pt) = pt_opt
                && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
            {
                hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                return;
            }
            let menubar_rect_px = ScreenRectPx::new(
                layout.menubar_pos_px.0,
                layout.menubar_pos_px.1,
                layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
                layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
            );
            let icon_rect_px = resolve_tray_icon_rect_px(
                tray_id,
                anchor_x_dip,
                is_primary,
                layout,
                scale,
                menubar_rect_px,
                &local_rects_hover,
                &rt_tray_hover,
            );
            let cursor_px = pt_opt.unwrap_or_else(|| {
                compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px))
            });

            // `TrayTooltipFsm` in `shell-ui` already drove `550 ms / 480 ms / 750 ms`.
            // Perform a live pre-show custom-popup check without stacking any secondary sleep!
            enum PreCheck {
                Suppressed { known_id: Option<String> },
                EvaluateLive { cur_gen: u64, active: Box<ActiveTrayHoverContext> },
                EvaluateFallback,
            }

            let pre_check = {
                let mut sess_guard = hover_session_dwell
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let sess = &mut *sess_guard;
                if let Some(ref active) = sess.active
                    && active.entry.id == tray_id
                {
                    if sess.suppressed_by_click || sess.suppressed_for_current_hover {
                        let known = sess
                            .detector
                            .is_known_custom_flyout(&active.stable_key)
                            .then(|| active.entry.id.clone());
                        PreCheck::Suppressed { known_id: known }
                    } else if sess.detector.has_active_custom_popup() {
                        sess.suppressed_for_current_hover = true;
                        let known = sess
                            .detector
                            .is_known_custom_flyout(&active.stable_key)
                            .then(|| active.entry.id.clone());
                        PreCheck::Suppressed { known_id: known }
                    } else if active.baseline_ready
                        && (active.owner_pid != 0 || active.owner_hwnd != 0)
                    {
                        PreCheck::EvaluateLive {
                            cur_gen: sess.generation,
                            active: Box::new(active.clone()),
                        }
                    } else {
                        PreCheck::EvaluateFallback
                    }
                } else {
                    PreCheck::EvaluateFallback
                }
            };

            match pre_check {
                PreCheck::Suppressed { known_id } => {
                    hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                    rt_tray_hover.broadcast_to_all_menubars(move |state| {
                        let _ = state.suppress_current_tray_tooltip_hover();
                        if let Some(ref id) = known_id {
                            state.mark_known_custom_flyout_id(id.clone(), true);
                        }
                    });
                    return;
                }
                PreCheck::EvaluateLive { cur_gen, active } => {
                    let current_windows = snapshot_tray_top_level_windows(
                        active.owner_pid,
                        active.owner_hwnd,
                        &active.tree_pids,
                    );
                    let geo = HoverGeoContext {
                        icon_rect_px,
                        cursor_px,
                        menubar_rect_px,
                        dpi_scale: scale,
                    };
                    let (blocked, known_id, should_arm_guard) = {
                        let mut sess = hover_session_dwell
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if sess.generation != cur_gen
                            || sess.suppressed_by_click
                            || sess.suppressed_for_current_hover
                        {
                            (true, None, false)
                        } else {
                            let _ = sess.detector.evaluate(&current_windows, geo);
                            if sess.detector.has_active_custom_popup() {
                                sess.suppressed_for_current_hover = true;
                                let known = sess
                                    .detector
                                    .is_known_custom_flyout(&active.stable_key)
                                    .then(|| active.entry.id.clone());
                                let arm = !sess.hover_guard_armed;
                                if arm {
                                    sess.hover_guard_armed = true;
                                }
                                (true, known, arm)
                            } else {
                                (false, None, false)
                            }
                        }
                    };
                    if blocked {
                        hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                        rt_tray_hover.broadcast_to_all_menubars(move |state| {
                            let _ = state.suppress_current_tray_tooltip_hover();
                            if let Some(ref id) = known_id {
                                state.mark_known_custom_flyout_id(id.clone(), true);
                            }
                        });
                        if should_arm_guard {
                            let sess_arm = Arc::clone(&hover_session_dwell);
                            thread::spawn(move || {
                                let popups = stabilize_tray_app_popups_excluding(
                                    &active.entry,
                                    Some(menubar_rect_px),
                                    false,
                                    false,
                                    &active.baseline_hwnds,
                                );
                                if !popups.is_empty() {
                                    arm_tray_hover_popup_guard(
                                        &active.entry,
                                        active.baseline_hwnds.clone(),
                                        popups,
                                        Some(menubar_rect_px),
                                        Some(icon_rect_px),
                                    );
                                    let refreshed = snapshot_tray_top_level_windows(
                                        active.owner_pid,
                                        active.owner_hwnd,
                                        &active.tree_pids,
                                    );
                                    let mut sess =
                                        sess_arm.lock().unwrap_or_else(|e| e.into_inner());
                                    if sess.generation == cur_gen && !sess.suppressed_by_click {
                                        let _ = sess.detector.evaluate(&refreshed, geo);
                                    }
                                }
                            });
                        }
                        return;
                    }
                }
                PreCheck::EvaluateFallback => {
                    // Fallback when `on_tray_pointer_move` did not run for `tray_id` (or its
                    // baseline is not yet ready): inspect live top-level windows with a temporary
                    // `ExternalTrayPopupDetector` to catch Condition C custom flyouts / `#32768`
                    // menus below the MenuBar without inheriting another icon's suppression lock.
                    let entry_opt = {
                        let guard = rt_tray_hover
                            .tray_entries
                            .read()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.iter().find(|t| t.id == tray_id).cloned()
                    };
                    if let Some(entry) = entry_opt {
                        let owner_ctx = resolve_tray_hover_owner_context(&entry);
                        let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
                        let owner_hwnd = owner_ctx.as_ref().map_or(entry.hwnd, |c| c.owner_hwnd);
                        let tree_pids = owner_ctx
                            .as_ref()
                            .map(|c| c.tree_pids.clone())
                            .unwrap_or_default();
                        let current_windows =
                            snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
                        let geo = HoverGeoContext {
                            icon_rect_px,
                            cursor_px,
                            menubar_rect_px,
                            dpi_scale: scale,
                        };
                        let mut fallback_detector = ExternalTrayPopupDetector::new();
                        fallback_detector.begin_hover(
                            entry.stable_key(),
                            owner_pid,
                            owner_hwnd,
                            tree_pids,
                            &current_windows,
                        );
                        if fallback_detector.evaluate(&current_windows, geo).is_some() {
                            hard_hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
                            rt_tray_hover.broadcast_to_all_menubars(move |state| {
                                let _ = state.suppress_current_tray_tooltip_hover();
                            });
                            return;
                        }
                    }
                }
            }

            let live_tooltip = rt_tray_hover
                .tray_entries
                .read()
                .ok()
                .and_then(|guard| {
                    guard
                        .iter()
                        .find(|t| t.id == tray_id)
                        .map(|t| t.tooltip.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_else(|| tooltip.to_string());

            show_tray_tooltip_bubble_on_monitor(
                tray_id,
                &live_tooltip,
                anchor_x_dip,
                Some(ctx),
                &rt_tray_hover,
                &pop_tray_hover,
            );
        }
        None => {
            hide_tray_tooltip_bubble(&rt_tray_hover, &pop_tray_hover);
        }
    });

    let rt_tray_rect = Arc::clone(&runtime);
    let local_rects_write = Arc::clone(&local_tray_rects);
    let ctx_tray_rect = Arc::clone(&monitor_ctx_provider);
    let on_tray_rect = Arc::new(move |id: Option<&str>, rect_dip: [f32; 4]| {
        let rect_px = if rect_dip[2] <= 0.0 || rect_dip[3] <= 0.0 {
            ScreenRectPx::new(0, 0, 0, 0)
        } else {
            let layout = ctx_tray_rect().dock_layout;
            let scale = layout.scale.max(0.5) as f32;
            let ox = layout.menubar_pos_px.0 as f32;
            let left = (ox + rect_dip[0] * scale).round() as i32;
            let right = (ox + (rect_dip[0] + rect_dip[2]) * scale).round() as i32;
            let top = layout.menubar_pos_px.1;
            let bottom = layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32;
            ScreenRectPx::new(left, top, right, bottom)
        };
        if let Some(tray_id) = id {
            let mut local = local_rects_write
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if rect_px.is_empty() {
                local.remove(tray_id);
            } else {
                local.insert(tray_id.to_string(), rect_px);
            }
        }
        if is_primary {
            rt_tray_rect.update_tray_screen_rect(id, rect_px);
        }
    });

    let rt_tray = Arc::clone(&runtime);
    let local_rects_click = Arc::clone(&local_tray_rects);
    let pop_tray_click = Arc::clone(&popovers);
    let hover_session_click = Arc::clone(&hover_session);
    let ctx_tray_click = Arc::clone(&monitor_ctx_provider);
    let on_tray_click = Arc::new(move |tray_id: &str, ev: TrayClickEvent| {
        let ctx = ctx_tray_click();
        rt_tray.set_active_focus_monitor(ctx.monitor_id);
        hard_hide_tray_tooltip_bubble(&rt_tray, &pop_tray_click);
        if let Ok(mut ctrl) = pop_tray_click.lock() {
            ctrl.close(&rt_tray);
        }
        rt_tray.broadcast_to_all_menubars_if(|state| {
            let _ = state.on_tray_mouse_button_down();
            false
        });
        let prev_hover = {
            let mut sess = hover_session_click
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sess.detector.mark_clicked();
            sess.generation = sess.generation.wrapping_add(1);
            sess.suppressed_for_current_hover = true;
            sess.suppressed_by_click = true;
            sess.leaving = false;
            let had_flyout = sess.detector.has_active_custom_popup();
            let prev_open_sent = sess.hover_open_sent;
            sess.hover_open_sent = false;
            sess.hover_guard_armed = false;
            let prev = if sess.active.as_ref().is_some_and(|a| a.entry.id == tray_id) {
                sess.active.clone()
            } else {
                sess.active.take()
            };
            set_tray_hover_winevent_watch(0, 0, None);
            prev.map(|p| (p, prev_open_sent, had_flyout))
        };

        let entry_opt = {
            let guard = rt_tray
                .tray_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            guard.iter().find(|t| t.id == tray_id).cloned()
        };
        if let Some(entry) = entry_opt {
            // Clear unread blinking lock-free before spawning Win32 click forwarding so collapsed
            // auto-peeking icons retract immediately across all monitors without holding locks
            // across `SendMessageTimeoutW` / `PostMessageW`.
            let _ = rt_tray.notify_tray_slot_clicked(entry.runtime_key(), &entry.id);
            let layout = ctx.dock_layout;
            let menubar_rect_px = ScreenRectPx::new(
                layout.menubar_pos_px.0,
                layout.menubar_pos_px.1,
                layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
                layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
            );
            let stored_rect = local_rects_click
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(tray_id)
                .copied()
                .or_else(|| {
                    if is_primary {
                        rt_tray
                            .tray_screen_rects
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .items
                            .get(tray_id)
                            .copied()
                    } else {
                        None
                    }
                });
            if let Some(r) = stored_rect {
                // Keep Shell_NotifyIconGetRect mirrored to the exact clicked monitor's MenuBar rect.
                rt_tray.update_tray_screen_rect(Some(tray_id), r);
            }
            let click_pt_phys = get_cursor_pos_px().unwrap_or_else(|| {
                if let Some(r) = stored_rect {
                    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
                } else {
                    (
                        layout.menubar_pos_px.0 + (layout.menubar_size_px.0 as i32 / 2),
                        layout.menubar_pos_px.1 + (layout.menubar_size_px.1 as i32 / 2),
                    )
                }
            });
            // Tray callback protocol (WM_CONTEXTMENU / NOTIFYICON_VERSION_4 wParam) requires
            // PHYSICAL screen pixels: icon center x, icon bottom inset 2 px — never DIP.
            let anchor_pt_phys = stored_rect
                .map(|r| compute_tray_click_anchor_pt_phys(r, Some(menubar_rect_px)))
                .unwrap_or((click_pt_phys.0, menubar_rect_px.bottom));
            let kind = match ev {
                TrayClickEvent::LeftClick => TrayClickKind::LeftClick,
                TrayClickEvent::DoubleClick => TrayClickKind::DoubleClick,
                TrayClickEvent::RightClick => TrayClickKind::RightClick,
            };
            thread::spawn(move || {
                struct TrayClickTlsCleanup;
                impl Drop for TrayClickTlsCleanup {
                    fn drop(&mut self) {
                        release_thread_tray_uia();
                    }
                }
                let _tls_cleanup = TrayClickTlsCleanup;
                if let Some((prev, prev_open_sent, had_flyout)) = prev_hover {
                    if prev_open_sent && prev.supports_nin_popup {
                        let _ = forward_tray_hover_leave(&prev.entry, click_pt_phys);
                    }
                    if prev.entry.id != entry.id
                        || (kind == TrayClickKind::RightClick && had_flyout)
                    {
                        dismiss_lingering_hover_popups_excluding(
                            &prev.entry,
                            &prev.baseline_hwnds,
                        );
                    }
                }
                // Never present any shell-drawn substitute menu: the native app owns 100% of its
                // tray menu / flyout lifetime. Outcomes are logged for diagnostics only.
                if let Err(err) = forward_tray_click_at_anchor(
                    &entry,
                    kind,
                    anchor_pt_phys.0,
                    anchor_pt_phys.1,
                    Some(menubar_rect_px),
                    stored_rect,
                ) {
                    eprintln!("[shell-app] forward_tray_click_at_anchor failed: {err}")
                }
            });
        }
    });

    let rt_tray_reorder = Arc::clone(&runtime);
    let ctx_tray_reorder = Arc::clone(&monitor_ctx_provider);
    let on_tray_reorder = Arc::new(move |commit: &TrayReorderCommit| {
        let mon_id = ctx_tray_reorder().monitor_id;
        rt_tray_reorder.commit_tray_reorder(commit, mon_id);
    });

    let rt_tray_expand = Arc::clone(&runtime);
    let ctx_tray_expand = Arc::clone(&monitor_ctx_provider);
    let on_tray_expand_changed = Arc::new(move |expanded: bool| {
        let mon_id = ctx_tray_expand().monitor_id;
        rt_tray_expand.set_tray_expanded_from_ui(expanded, mon_id);
    });

    let rt_scroll = Arc::clone(&runtime);
    let hud_scroll = Arc::clone(&volume_hud);
    let on_volume_scroll = Arc::new(move |delta_percent: i8| {
        let (applied, desired_muted) = rt_scroll.apply_user_volume_delta(delta_percent);
        if !rt_scroll.is_control_center_open()
            && let Ok(mut hud) = hud_scroll.lock()
        {
            hud.show(applied, desired_muted, &rt_scroll, monotonic_now_ms());
        }
    });

    let rt_clock_alt = Arc::clone(&runtime);
    let on_clock_alt_click = Arc::new(move || {
        let _ = rt_clock_alt.toggle_do_not_disturb();
    });

    let rt_net_hover = Arc::clone(&runtime);
    let pop_net_hover = Arc::clone(&popovers);
    let ctx_net_hover = Arc::clone(&monitor_ctx_provider);
    let on_network_hover = Arc::new(move |hover_ev: Option<(&str, f32)>| match hover_ev {
        Some((tooltip, anchor_x_dip)) => {
            let ctx = ctx_net_hover();
            if !rt_net_hover.is_headless
                && let Some(pt) = get_cursor_pos_px()
            {
                let layout = ctx.dock_layout;
                let scale = (layout.scale as f32).max(0.5);
                let local_x = (pt.0 - layout.menubar_pos_px.0) as f32 / scale;
                let local_y = (pt.1 - layout.menubar_pos_px.1) as f32 / scale;
                if (local_x - anchor_x_dip).abs() > 16.0
                    || !(0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
                {
                    hide_menubar_network_hover_tooltip(&rt_net_hover, &pop_net_hover);
                    return;
                }
            }
            show_menubar_network_hover_tooltip_on_monitor(
                tooltip,
                anchor_x_dip,
                Some(ctx),
                &rt_net_hover,
                &pop_net_hover,
            );
        }
        None => {
            hide_menubar_network_hover_tooltip(&rt_net_hover, &pop_net_hover);
        }
    });

    MenuBarCallbacks {
        on_popover_trigger: Some(on_popover_trigger),
        on_popover_hover: Some(on_popover_hover),
        on_network_hover: Some(on_network_hover),
        on_tray_hover: Some(on_tray_hover),
        on_tray_tooltip_hard_hide: Some(on_tray_tooltip_hard_hide),
        on_tray_pointer_move: Some(on_tray_pointer_move),
        on_tray_click: Some(on_tray_click),
        on_tray_rect: Some(on_tray_rect),
        on_tray_reorder: Some(on_tray_reorder),
        on_tray_expand_changed: Some(on_tray_expand_changed),
        on_tray_drag_capture_changed: Some(drag_capture_cb),
        on_volume_scroll: Some(on_volume_scroll),
        on_clock_alt_click: Some(on_clock_alt_click),
        ..MenuBarCallbacks::default()
    }
}

