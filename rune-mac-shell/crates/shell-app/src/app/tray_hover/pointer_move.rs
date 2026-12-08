//! Immediate system-tray pointer entry, hover-open delay, seam-crossing grace, and exit
//! monitoring worker callbacks.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use shell_ui::TrayPointerMoveCallback;
use shell_win32::tray::compute_tray_anchor_pt_phys;
use shell_win32::{
    HoverGeoContext, ScreenRectPx, TrayIconEntry, TrayStableKey,
    dismiss_lingering_hover_popups_excluding, forward_tray_hover_leave, forward_tray_hover_move,
    forward_tray_hover_move_immediate, forward_tray_hover_open, get_cursor_pos_px,
    resolve_tray_hover_owner_context, set_tray_hover_winevent_watch,
    snapshot_tray_top_level_windows, stabilize_tray_app_popups_excluding,
};

use crate::layout::ShellWindowLayout;
use crate::popovers::{
    PopoverController, PopoverMonitorContext, cursor_within_tray_icon,
    hard_hide_tray_tooltip_bubble,
};
use crate::state::ShellRuntime;

use super::popup_geometry::{
    is_cursor_inside_tray_popup_below_menubar, menubar_rect_from_layout, resolve_tray_icon_rect_px,
};
use super::session::{
    ActiveTrayHoverContext, TrayHoverSessionState, TrayHoverWinEventSignal,
    clear_active_hover_session,
};
use super::winevent_worker::ensure_tray_hover_winevent_worker;

#[allow(clippy::large_enum_variant)]
enum MoveAction {
    InIconMove {
        suppressed_by_click: bool,
    },
    EnterNew {
        prev_opt: Option<Box<(ActiveTrayHoverContext, bool, bool, bool)>>,
        cur_gen: u64,
        stable_key: TrayStableKey,
        already_known_flyout: bool,
        win_tx: std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>,
    },
}

struct EnterWorkerArgs {
    cur_gen: u64,
    stable_key: TrayStableKey,
    win_tx: std::sync::mpsc::SyncSender<TrayHoverWinEventSignal>,
    entry: TrayIconEntry,
    pt: (i32, i32),
    icon_rect_px: ScreenRectPx,
    menubar_rect_px: ScreenRectPx,
    scale: f32,
    open_delay_ms: u64,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
}

enum LeavePollStep {
    Continue,
    Done,
}

pub(super) fn build_tray_pointer_move_callback(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    hover_session: Arc<Mutex<TrayHoverSessionState>>,
    local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
) -> TrayPointerMoveCallback {
    Arc::new(move |move_ev: Option<(&str, f32)>| {
        let ctx = monitor_ctx_provider();
        let layout = ctx.dock_layout;
        let scale = layout.scale.max(0.5) as f32;
        let menubar_rect_px = menubar_rect_from_layout(layout);
        match move_ev {
            Some((tray_id, anchor_x_dip)) => {
                handle_tray_pointer_enter_or_move(
                    tray_id,
                    anchor_x_dip,
                    is_primary,
                    layout,
                    scale,
                    menubar_rect_px,
                    &local_tray_rects,
                    &hover_session,
                    &runtime,
                    &popovers,
                );
            }
            None => {
                handle_tray_pointer_leave(&hover_session, &runtime);
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_tray_pointer_enter_or_move(
    tray_id: &str,
    anchor_x_dip: f32,
    is_primary: bool,
    layout: ShellWindowLayout,
    scale: f32,
    menubar_rect_px: ScreenRectPx,
    local_tray_rects: &Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let pt_opt = get_cursor_pos_px();
    if anchor_x_dip > 0.0
        && let Some(pt) = pt_opt
        && !cursor_within_tray_icon(pt, layout.menubar_pos_px, scale, anchor_x_dip)
    {
        return;
    }
    let entry_opt = {
        let guard = runtime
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
        local_tray_rects,
        runtime,
    );
    let anchor_pt_phys = compute_tray_anchor_pt_phys(icon_rect_px, Some(menubar_rect_px));

    let action = transition_hover_session_on_move(
        hover_session,
        runtime,
        popovers,
        &entry,
        menubar_rect_px,
        icon_rect_px,
        scale,
        anchor_x_dip,
        anchor_pt_phys,
        pt,
    );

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
                runtime.broadcast_to_all_menubars(move |state| {
                    state.mark_known_custom_flyout_id(id_known.clone(), true);
                });
            }
            let open_delay_ms = u64::from(
                runtime
                    .current_motion_config()
                    .tunables
                    .tray_hover_open_ms
                    .max(40),
            );
            spawn_enter_new_tray_hover_worker(
                prev_opt,
                EnterWorkerArgs {
                    cur_gen,
                stable_key,
                win_tx,
                entry,
                pt,
                icon_rect_px,
                menubar_rect_px,
                scale,
                open_delay_ms,
                hover_session: Arc::clone(hover_session),
                runtime: Arc::clone(runtime),
                    popovers: Arc::clone(popovers),
                },
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn transition_hover_session_on_move(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    entry: &TrayIconEntry,
    menubar_rect_px: ScreenRectPx,
    icon_rect_px: ScreenRectPx,
    scale: f32,
    anchor_x_dip: f32,
    anchor_pt_phys: (i32, i32),
    pt: (i32, i32),
) -> MoveAction {
    let mut sess_guard = hover_session.lock().unwrap_or_else(|e| e.into_inner());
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
        return MoveAction::InIconMove {
            suppressed_by_click: sess.suppressed_by_click,
        };
    }

    let prev_hover_open_sent = sess.hover_open_sent;
    let prev_had_popup = sess.detector.has_active_custom_popup();
    let prev_menubar_bottom = sess
        .active
        .as_ref()
        .map_or(menubar_rect_px.bottom, |a| a.menubar_rect_px.bottom);
    let prev_cursor_in_popup =
        pt.1 >= prev_menubar_bottom && sess.detector.is_cursor_inside_active_popup(pt);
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
    let already_known_flyout = sess.detector.is_known_custom_flyout(&stable_key);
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
    let win_tx = ensure_tray_hover_winevent_worker(sess, hover_session, runtime, popovers);
    MoveAction::EnterNew {
        prev_opt,
        cur_gen,
        stable_key,
        already_known_flyout,
        win_tx,
    }
}

fn spawn_enter_new_tray_hover_worker(
    prev_opt: Option<Box<(ActiveTrayHoverContext, bool, bool, bool)>>,
    args: EnterWorkerArgs,
) {
    thread::spawn(move || {
        dismiss_previous_tray_hover(prev_opt, &args.entry.id, args.pt);

        let Some((supports_nin_popup, reentered_popup)) =
            init_tray_hover_baseline_and_watch(&args)
        else {
            return;
        };

        if reentered_popup {
            let rt_ui = Arc::clone(&args.runtime);
            let pop_ui = Arc::clone(&args.popovers);
            args.runtime.menubar_handle.update(move |_, _| {
                hard_hide_tray_tooltip_bubble(&rt_ui, &pop_ui);
            });
            args.runtime.broadcast_to_all_menubars(move |state| {
                let _ = state.suppress_current_tray_tooltip_hover();
            });
        }

        let still_active_for_move = {
            let sess = args
                .hover_session
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            sess.generation == args.cur_gen && !sess.suppressed_by_click
        };
        if !still_active_for_move {
            return;
        }

        // `t = 0 ms`: immediately send unthrottled `WM_MOUSEMOVE`.
        let _ = forward_tray_hover_move_immediate(&args.entry, args.pt, Some(args.icon_rect_px));

        if !supports_nin_popup {
            return;
        }

        wait_and_forward_tray_hover_open(
            &args.entry,
            args.cur_gen,
            args.open_delay_ms,
            &args.hover_session,
        );
    });
}

fn dismiss_previous_tray_hover(
    prev_opt: Option<Box<(ActiveTrayHoverContext, bool, bool, bool)>>,
    next_entry_id: &str,
    pt: (i32, i32),
) {
    let Some(prev_box) = prev_opt else {
        return;
    };
    let (prev, prev_open_sent, prev_had_popup, prev_in_popup) = *prev_box;
    if prev.entry.id != next_entry_id {
        if prev_open_sent && prev.supports_nin_popup && !prev_in_popup {
            let _ = forward_tray_hover_leave(&prev.entry, pt);
        }
        if prev_had_popup && !prev_in_popup {
            dismiss_lingering_hover_popups_excluding(&prev.entry, &prev.baseline_hwnds);
        }
    }
}

fn init_tray_hover_baseline_and_watch(args: &EnterWorkerArgs) -> Option<(bool, bool)> {
    let owner_ctx = resolve_tray_hover_owner_context(&args.entry);
    let owner_pid = owner_ctx.as_ref().map_or(0, |c| c.owner_pid);
    let owner_hwnd = owner_ctx.as_ref().map_or(args.entry.hwnd, |c| c.owner_hwnd);
    let tree_pids = owner_ctx
        .as_ref()
        .map(|c| c.tree_pids.clone())
        .unwrap_or_default();
    let supports_nin_popup = owner_ctx.as_ref().is_some_and(|c| {
        c.effective_version >= 4 || (c.effective_version == 0 && !c.version_verified)
    });

    let initial_windows = snapshot_tray_top_level_windows(owner_pid, owner_hwnd, &tree_pids);
    let baseline_hwnds: HashSet<isize> = initial_windows
        .iter()
        .filter(|w| w.hwnd != 0 && w.is_visible && w.cloaked == 0)
        .map(|w| w.hwnd)
        .collect();
    let init_geo = HoverGeoContext {
        icon_rect_px: args.icon_rect_px,
        cursor_px: args.pt,
        menubar_rect_px: args.menubar_rect_px,
        dpi_scale: args.scale,
    };

    let mut sess = args
        .hover_session
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if sess.generation != args.cur_gen || sess.suppressed_by_click {
        return None;
    }
    sess.detector.begin_hover(
        args.stable_key.clone(),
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
    // Register WinEvent watch strictly inside `sess_watch` lock under the verified `cur_gen` so a
    // stale entry thread can never overwrite or clear a newer icon's watch.
    if owner_pid != 0 || owner_hwnd != 0 {
        let tx_cb = args.win_tx.clone();
        let cur_gen = args.cur_gen;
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
    Some((supports_nin_popup, hit.is_some()))
}

fn wait_and_forward_tray_hover_open(
    entry: &TrayIconEntry,
    cur_gen: u64,
    open_delay_ms: u64,
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
) {
    // Precisely wait `motion_config.tray_hover_open_ms` (default 200 ms)
    // before delivering `NIN_POPUPOPEN (0x0406)` for `uVersion >= 4`.
    thread::sleep(Duration::from_millis(open_delay_ms));
    let open_anchor_opt = {
        let sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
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
                    a.icon_rect_px,
                )
            })
        }
    };
    let Some((
        live_anchor_pt_phys,
        live_anchor_x_dip,
        live_menubar_pos,
        live_scale,
        live_icon_rect_px,
    )) = open_anchor_opt
    else {
        return;
    };

    let cur_pt = get_cursor_pos_px().unwrap_or(live_anchor_pt_phys);
    if live_anchor_x_dip > 0.0
        && !cursor_within_tray_icon(cur_pt, live_menubar_pos, live_scale, live_anchor_x_dip)
    {
        return;
    }

    let mark_sent = {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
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
        let _ = forward_tray_hover_open(entry, cur_pt, live_anchor_pt_phys, Some(live_icon_rect_px));
    }
}

fn handle_tray_pointer_leave(
    hover_session: &Arc<Mutex<TrayHoverSessionState>>,
    runtime: &Arc<ShellRuntime>,
) {
    let seam_grace_ms = u64::from(
        runtime
            .current_motion_config()
            .tunables
            .tray_hover_seam_grace_ms
            .clamp(40, 150),
    );
    let leave_opt = {
        let mut sess = hover_session.lock().unwrap_or_else(|e| e.into_inner());
        if sess.suppressed_by_click {
            // Never emit `NIN_POPUPCLOSE` or dismiss clicked menus; clear hover state
            // cleanly so returning to this icon later starts a fresh session.
            clear_active_hover_session(&mut sess);
            sess.generation = sess.generation.wrapping_add(1);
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
        spawn_tray_hover_leave_worker(
            prev_ctx,
            leave_gen,
            initial_hover_open_sent,
            seam_grace_ms,
            Arc::clone(hover_session),
            Arc::clone(runtime),
        );
    }
}

fn spawn_tray_hover_leave_worker(
    prev_ctx: ActiveTrayHoverContext,
    leave_gen: u64,
    initial_hover_open_sent: bool,
    seam_grace_ms: u64,
    sess_leave: Arc<Mutex<TrayHoverSessionState>>,
    rt_leave: Arc<ShellRuntime>,
) {
    thread::spawn(move || {
        let margin_px = (6.0 * prev_ctx.dpi_scale).round() as i32;
        let Some(mut known_synced) = run_leave_seam_grace_window(
            &prev_ctx,
            leave_gen,
            seam_grace_ms,
            &sess_leave,
            &rt_leave,
        ) else {
            return;
        };

        for _ in 0..750 {
            match run_leave_poll_step(
                &prev_ctx,
                leave_gen,
                initial_hover_open_sent,
                margin_px,
                &mut known_synced,
                &sess_leave,
                &rt_leave,
            ) {
                LeavePollStep::Continue => thread::sleep(Duration::from_millis(80)),
                LeavePollStep::Done => return,
            }
        }

        finalize_timeout_leave(
            &prev_ctx,
            leave_gen,
            initial_hover_open_sent,
            &sess_leave,
        );
    });
}

fn run_leave_seam_grace_window(
    prev_ctx: &ActiveTrayHoverContext,
    leave_gen: u64,
    seam_grace_ms: u64,
    sess_leave: &Arc<Mutex<TrayHoverSessionState>>,
    rt_leave: &Arc<ShellRuntime>,
) -> Option<bool> {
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
            return None;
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
            let mut sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
            if sess.generation != leave_gen || sess.suppressed_by_click {
                return None;
            }
            let _ = sess.detector.evaluate(&live_wins, geo);
            !known_synced && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key)
        };
        if newly_known {
            known_synced = true;
            sync_known_flyout_to_menubars(rt_leave, &prev_ctx.entry.id);
        }
    }
    Some(known_synced)
}

fn run_leave_poll_step(
    prev_ctx: &ActiveTrayHoverContext,
    leave_gen: u64,
    initial_hover_open_sent: bool,
    margin_px: i32,
    known_synced: &mut bool,
    sess_leave: &Arc<Mutex<TrayHoverSessionState>>,
    rt_leave: &Arc<ShellRuntime>,
) -> LeavePollStep {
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
        let mut sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation != leave_gen || sess.suppressed_by_click {
            return LeavePollStep::Done;
        }
        let _ = sess.detector.evaluate(&live_wins, geo);
        let newly_known =
            !*known_synced && sess.detector.is_known_custom_flyout(&prev_ctx.stable_key);
        let inside_popup = is_cursor_inside_tray_popup_below_menubar(
            &sess.detector,
            cur_pt,
            prev_ctx.menubar_rect_px,
            margin_px,
        );
        let done = if !in_icon && !inside_popup {
            let should_send_close =
                (sess.hover_open_sent || initial_hover_open_sent) && prev_ctx.supports_nin_popup;
            let had_popup = sess.detector.has_active_custom_popup();
            clear_active_hover_session(&mut sess);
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
        *known_synced = true;
        sync_known_flyout_to_menubars(rt_leave, &prev_ctx.entry.id);
    }

    if let Some((should_send_close, had_popup)) = finalize {
        if should_send_close {
            let _ = forward_tray_hover_leave(&prev_ctx.entry, cur_pt);
        }
        if had_popup {
            thread::sleep(Duration::from_millis(120));
            let allow_dismiss = {
                let sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
                sess.generation == leave_gen && !sess.suppressed_by_click
            };
            if allow_dismiss {
                dismiss_lingering_hover_popups_excluding(
                    &prev_ctx.entry,
                    &prev_ctx.baseline_hwnds,
                );
            }
        }
        return LeavePollStep::Done;
    }

    LeavePollStep::Continue
}

fn finalize_timeout_leave(
    prev_ctx: &ActiveTrayHoverContext,
    leave_gen: u64,
    initial_hover_open_sent: bool,
    sess_leave: &Arc<Mutex<TrayHoverSessionState>>,
) {
    let final_close = {
        let mut sess = sess_leave.lock().unwrap_or_else(|e| e.into_inner());
        if sess.generation == leave_gen && !sess.suppressed_by_click {
            let should_send_close =
                (sess.hover_open_sent || initial_hover_open_sent) && prev_ctx.supports_nin_popup;
            let had_popup = sess.detector.has_active_custom_popup();
            clear_active_hover_session(&mut sess);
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
            dismiss_lingering_hover_popups_excluding(&prev_ctx.entry, &prev_ctx.baseline_hwnds);
        }
    }
}

fn sync_known_flyout_to_menubars(runtime: &ShellRuntime, tray_id: &str) {
    let known_id = tray_id.to_string();
    runtime.broadcast_to_all_menubars(move |state| {
        state.mark_known_custom_flyout_id(known_id.clone(), true);
    });
}
