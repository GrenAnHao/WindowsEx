//! Multi-window Dock hover fan (`WindowFan`) content builder, thumbnail capture worker,
//! monitor-aware opener, and selection action handler.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_compositor::PopoverAnchor;
use shell_ui::{
    PopoverContent, RgbaImage, UiLocale, WINDOW_FAN_MAX_CARDS, WindowFanCard,
    is_virtual_apps_launcher_id,
};
use shell_win32::{
    MinAnimateSuppressor, focus_specific_hwnd, restore_or_reopen_hwnd,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic};

use crate::state::{ShellRuntime, WINDOW_FAN_MIN_WINDOWS};

use super::controller::{ActivePopoverSource, PopoverController, PopoverMonitorContext};
use super::window_fan_stream::run_window_fan_live_stream;

/// Builds the frame-0 [`PopoverContent::WindowFan`] payload for `app_id` (returning `None` if the
/// app does not currently have `>= 1` open windows). Populates cached fallback app icons
/// immediately with zero disk/Win32 I/O and returns `(hwnd, is_minimized)` capture targets for the
/// asynchronous background thumbnail worker (capped at [`WINDOW_FAN_MAX_CARDS`]).
pub fn build_window_fan_content(
    app_id: &str,
    locale: UiLocale,
    runtime: &ShellRuntime,
) -> Option<(PopoverContent, Vec<(isize, bool)>)> {
    if is_virtual_apps_launcher_id(app_id) {
        return None;
    }
    let entry = runtime.find_dock_entry_by_app_id(app_id)?;
    if entry.windows.len() < WINDOW_FAN_MIN_WINDOWS {
        return None;
    }
    let fallback_icon: Option<RgbaImage> = runtime.icon_store.dock_fallback_rgba(&entry.app_id);
    let mut cards = Vec::with_capacity(entry.windows.len().min(WINDOW_FAN_MAX_CARDS));
    let mut targets = Vec::with_capacity(entry.windows.len().min(WINDOW_FAN_MAX_CARDS));
    // Display background/older windows on the left and the active/frontmost window on the right
    // (top of the fanned hand), matching MacDock's arc ordering.
    let mut ordered: Vec<_> = entry.windows.iter().take(WINDOW_FAN_MAX_CARDS).collect();
    ordered.reverse();
    ordered.sort_by_key(|w| w.is_active);
    for w in ordered {
        let title = if w.title.trim().is_empty() {
            entry.title.clone()
        } else {
            w.title.clone()
        };
        let mut card = WindowFanCard::new(w.hwnd, title, w.is_active, w.is_minimized)
            .with_app_icon(fallback_icon.clone());
        if let Some((cached_img, aspect_milli)) = runtime.peek_window_fan_preview(w.hwnd) {
            card = card
                .with_thumbnail(Some(cached_img))
                .with_aspect_ratio(f32::from(aspect_milli) / 1000.0);
        }
        if !w.is_minimized && w.hwnd != 0 {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(HWND(w.hwnd as *mut _), &mut rc) }.is_ok() {
                let rw = rc.right - rc.left;
                let rh = rc.bottom - rc.top;
                if rw > 80 && rh > 80 {
                    card = card.with_aspect_ratio(rh as f32 / rw as f32);
                }
            }
        }
        cards.push(card);
        targets.push((w.hwnd, w.is_minimized));
    }
    Some((
        PopoverContent::WindowFan {
            app_id: entry.app_id,
            app_name: entry.title,
            windows: cards,
            locale,
        },
        targets,
    ))
}

/// Spawns a single bounded background MTA worker that hydrates minimized Genie preview snapshots
/// once and streams live GPU-downscaled (`<= 384x260 px`) WGC frames for up to
/// [`WINDOW_FAN_MAX_CARDS`] non-minimized windows while `req_id` remains current.
pub fn spawn_window_fan_thumbnail_worker(
    req_id: u64,
    targets: Vec<(isize, bool)>,
    runtime: Arc<ShellRuntime>,
) {
    if targets.is_empty() {
        return;
    }
    crate::os_services::thread_pool::submit_mta(move || {
        run_window_fan_live_stream(req_id, targets, runtime);
    });
}


/// Opens the non-activating hover-dwell [`PopoverContent::WindowFan`] flyout above a running
/// Dock icon (`>= 1` open windows) on `monitor_ctx`. Returns `true` if the flyout was shown, or
/// `false` if suppressed (non-fan popover already open, `0` windows, or virtual `rune:apps` icon).
#[allow(dead_code)]
pub fn open_window_fan_on_monitor(
    app_id: &str,
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) -> bool {
    let locale = runtime.locale();
    let Some((content, targets)) = build_window_fan_content(app_id, locale, runtime) else {
        return false;
    };
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    let Ok(mut ctrl) = popovers.lock() else {
        return false;
    };
    if ctrl.is_non_fan_popover_open() {
        return false;
    }
    let req_id = runtime.next_fan_request_id();
    let animate = ctrl.active_source.is_none();
    ctrl.show_content_on_monitor(
        ActivePopoverSource::DockWindowFan(app_id.to_string()),
        anchor,
        Some(monitor_ctx),
        content,
        animate,
        true,
        runtime,
        popovers,
    );
    drop(ctrl);
    spawn_window_fan_thumbnail_worker(req_id, targets, Arc::clone(runtime));
    true
}

/// Executes selection of a [`WindowFanCard`] (`hwnd`, `is_minimized`): commits any temporarily
/// peek-woken minimized window directly in place (zero Genie double-reveal), restores untouched
/// minimized windows via the Genie actor (falling back to `restore_or_reopen_hwnd`), or raises
/// visible windows via `focus_specific_hwnd`.
pub fn handle_window_fan_select_action(hwnd: isize, is_minimized: bool, runtime: &Arc<ShellRuntime>) {
    if hwnd == 0 {
        return;
    }
    let _ = runtime.advance_focus_intent_gen();
    let committed_peek_wake = runtime.commit_window_fan_peek_restore(hwnd);
    let currently_iconic = unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool();
    let relaunch_path = runtime.relaunch_path_for_app(None, hwnd);
    if committed_peek_wake {
        let genie_client = runtime.genie_client();
        thread::spawn(move || {
            if currently_iconic {
                let _suppress = MinAnimateSuppressor::suppress();
                if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                    eprintln!("[shell-app] WindowFan restore_or_reopen_hwnd failed: {err}");
                }
            } else if let Err(err) = focus_specific_hwnd(hwnd) {
                eprintln!("[shell-app] WindowFan focus_specific_hwnd failed: {err}");
            }
            if let Some(client) = genie_client {
                client.pre_capture(hwnd);
            }
        });
        return;
    }

    let actually_minimized = if runtime.is_headless {
        is_minimized
    } else {
        currently_iconic
    };
    let animations_disabled = runtime.are_window_animations_disabled();
    if actually_minimized && !animations_disabled && let Some(client) = runtime.genie_client() {
        let icon_rect = runtime.dock_slot_screen_rect_px(None, hwnd);
        let dock_hwnd = runtime.dock_hwnd();
        let duration_ms = runtime
            .current_motion_config()
            .measured
            .unminimize_genie_ms;
        client.restore(
            hwnd,
            relaunch_path,
            icon_rect,
            dock_hwnd,
            duration_ms,
            false,
        );
        return;
    }
    thread::spawn(move || {
        if actually_minimized {
            let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
            if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                eprintln!("[shell-app] WindowFan restore_or_reopen_hwnd failed: {err}");
            }
        } else if let Err(err) = focus_specific_hwnd(hwnd) {
            eprintln!("[shell-app] WindowFan focus_specific_hwnd failed: {err}");
        }
    });
}

