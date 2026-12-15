//! Floating top-right desktop Toast Notification Banner window controller (Tasks 3.3 & 3.4).
//!
//! Bridges `shell_app::os_services::wpn` (`WpnEvent`, `activate`, `balloon`, `SHQueryUserNotificationState`),
//! `shell_ui::toast_banner` (`ToastBannerState`, `ToastPresentationPolicy`), and
//! `shell_compositor::toast_banner` (`ToastBannerSurfaceController`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use rune::WindowHandle;
use shell_compositor::{
    CursorMonitorInfo, DockSurfaceEvent, TOAST_BANNER_DEFAULT_CORNER_RADIUS_DIP,
    TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP, TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
    TOAST_BANNER_DEFAULT_TOP_GAP_DIP, ToastBannerPlacement, ToastBannerSurfaceController,
    compute_toast_banner_placement, get_cursor_monitor_info,
};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, POPOVER_SHADOW_MARGIN_DIP, RgbaImage, TOAST_BANNER_DEFAULT_HEIGHT_DIP,
    TOAST_BANNER_WIDTH_DIP, ToastBannerCallbacks, ToastBannerInput, ToastBannerState,
    ToastPresentationPolicy, ToastPushOutcome,
};
use shell_win32::ShellTrayBalloonEvent;

use crate::os_services::wpn::{
    ActivationTarget, NIN_BALLOONTIMEOUT, TrayBalloon, TrayBalloonAction,
    TrayBalloonCallbackTarget, WpnEvent, WpnNotification, activate_notification_async,
    convert_tray_balloon, post_balloon_event, post_balloon_show, post_balloon_user_click,
    query_user_notification_state,
};
use crate::os_services::wpn_notification_to_system_item_on_mta;
use crate::popovers::{PopoverController, build_notification_center_state};
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

fn refresh_notification_center_if_open(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if !runtime.is_notification_center_open() {
        return;
    }
    let rt_nc = Arc::clone(runtime);
    let pop_nc = Arc::clone(popovers);
    runtime.popover_handle.update(move |state, _| {
        let _stage = enter_ui_stage(UiStage::StatusApply);
        if let Ok(mut ctrl) = pop_nc.try_lock() {
            ctrl.refresh_open_notification_center_in_place_with_state(
                Some(state),
                &rt_nc,
                &pop_nc,
            );
        } else {
            let next_nc = build_notification_center_state(&rt_nc);
            state.update_notification_center(next_nc);
        }
    });
}

/// Converts a [`WpnNotification`] and optional straight-alpha RGBA icon into a
/// `shell_ui::ToastBannerInput`.
pub fn build_toast_banner_input(
    notif: &WpnNotification,
    icon_rgba: Option<RgbaImage>,
) -> ToastBannerInput {
    ToastBannerInput::new(
        notif.id,
        notif.aumid.clone(),
        notif.app_name.clone(),
        notif.title.clone(),
        notif.body.clone(),
    )
    .with_tag(notif.tag.clone())
    .with_group(notif.group.clone())
    .with_arrival_time(notif.arrival_unix_secs)
    .with_icon_rgba(icon_rgba)
}

/// Pure-Rust presentation policy evaluation helper combining Shell Do Not Disturb, pre-takeover
/// `NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0`, and raw `SHQueryUserNotificationState`.
#[cfg(test)]
#[inline]
pub fn evaluate_toast_presentation_policy(
    is_dnd_enabled: bool,
    user_originally_disabled: bool,
    quns_state: i32,
) -> shell_ui::ToastPresentationDecision {
    ToastPresentationPolicy::from_quns(is_dnd_enabled, user_originally_disabled, quns_state)
        .evaluate()
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn estimate_content_size_from_rects(
    backdrop_rects_dip: &[[f32; 4]],
    hit_rects_dip: &[[f32; 4]],
    shadow_margin_dip: f32,
) -> (f32, f32) {
    let margin = shadow_margin_dip.max(0.0);
    let max_bottom = backdrop_rects_dip
        .iter()
        .chain(hit_rects_dip.iter())
        .map(|r| (r[1] - margin + r[3]).max(0.0))
        .fold(0.0_f32, f32::max);
    if max_bottom <= 0.0 {
        return (0.0, 0.0);
    }
    (
        TOAST_BANNER_WIDTH_DIP,
        max_bottom.max(TOAST_BANNER_DEFAULT_HEIGHT_DIP).ceil(),
    )
}

/// Top-level floating desktop Toast Notification Banner window controller owned by `shell-app`.
pub struct ToastBannerController {
    banner_handle: rune::AppHandle<ToastBannerState>,
    window_handle: Option<WindowHandle>,
    surface: Option<ToastBannerSurfaceController>,
    active_monitor: Option<CursorMonitorInfo>,
    last_placement: Option<ToastBannerPlacement>,
    last_hit_rects_dip: Vec<[f32; 4]>,
    last_backdrop_rects_dip: Vec<[f32; 4]>,
    visible_atomic: Arc<AtomicBool>,
    pending_show: bool,
    reduce_transparency: bool,
    release_on_close: bool,
}

impl ToastBannerController {
    /// Creates a new [`ToastBannerController`] bound to `banner_handle`.
    pub fn new(
        banner_handle: rune::AppHandle<ToastBannerState>,
        release_on_close: bool,
    ) -> Self {
        Self {
            banner_handle,
            window_handle: None,
            surface: None,
            active_monitor: None,
            last_placement: None,
            last_hit_rects_dip: Vec::new(),
            last_backdrop_rects_dip: Vec::new(),
            visible_atomic: Arc::new(AtomicBool::new(false)),
            pending_show: false,
            reduce_transparency: false,
            release_on_close,
        }
    }

    #[allow(dead_code)]
    pub fn visible_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.visible_atomic)
    }

    fn set_visible_flag(&self, visible: bool) {
        self.visible_atomic.store(visible, Ordering::Release);
    }

    /// Attaches styling, `WM_NCHITTEST` precision click-through, `PointerLeave` hover cleanup, and
    /// Tier 3 DirectComposition `HostBackdrop` to the newly created Rune toast banner HWND.
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &ShellRuntime,
    ) {
        self.window_handle = Some(handle.clone());
        runtime.register_own_hwnd(hwnd);
        runtime.set_toast_banner_hwnd(hwnd);

        let banner_for_leave = self.banner_handle.clone();
        let event_hook: shell_compositor::DockSurfaceEventHook = Arc::new(move |ev| {
            if matches!(ev, DockSurfaceEvent::PointerLeave) {
                banner_for_leave.update(|state, _| {
                    state.clear_all_hover();
                });
            }
        });

        match ToastBannerSurfaceController::attach_with_event_hook(hwnd, Some(event_hook)) {
            Ok(mut surface) => {
                if let Some(style) = runtime
                    .resolved_backdrop_style(shell_compositor::BackdropStyle::notification_banner())
                {
                    surface.set_backdrop_style(style);
                }
                self.surface = Some(surface);
            }
            Err(err) => {
                shell_win32::log_warn(format!(
                    "toast_banner attach_with_event_hook failed: {err}"
                ));
                self.surface = None;
            }
        }

        self.reduce_transparency = runtime.effective_backdrop_disabled();
        if !self.last_hit_rects_dip.is_empty() || !self.last_backdrop_rects_dip.is_empty() {
            self.pending_show = false;
            self.present_live();
            if self.surface.as_ref().is_some_and(|s| s.is_visible()) {
                shell_win32::log_info(format!(
                    "toast_banner presented {} card(s)",
                    self.last_backdrop_rects_dip
                        .len()
                        .max(self.last_hit_rects_dip.len())
                ));
            }
        } else if self.pending_show {
            // `submit_banner` woke this windowless surface before `update()` emitted its first
            // `on_rects_changed`; pre-size/position AND release `WM_PAINT` suppression + `SW_HIDE`
            // (keeping click-through and backdrop hidden) so Rune pumps Frame 0 and drains the
            // queued `push_with_policy` update.
            let placement = self.last_placement.unwrap_or_else(|| {
                let monitor = *self
                    .active_monitor
                    .get_or_insert_with(get_cursor_monitor_info);
                let p = compute_toast_banner_placement(
                    (TOAST_BANNER_WIDTH_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP),
                    MENUBAR_HEIGHT_DIP,
                    TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
                    TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
                    TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
                    monitor,
                );
                self.last_placement = Some(p);
                p
            });
            handle.resize_instant(placement.outer_window_size_dip);
            handle.set_position((
                placement.outer_window_rect_px.left,
                placement.outer_window_rect_px.top,
            ));
            if let Some(surface) = self.surface.as_mut()
                && let Err(err) = surface.prepare_pending_show(placement)
            {
                shell_win32::log_warn(format!("toast_banner prepare_pending_show failed: {err}"));
            }
            self.set_visible_flag(true);
        } else {
            self.hide_surface();
            if self.release_on_close {
                self.banner_handle.hide();
            }
        }
    }

    /// Tears down the compositor surface when Rune releases the windowless HWND.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        if let Some(surface) = self.surface.take() {
            let old_hwnd = surface.hwnd();
            drop(surface);
            if old_hwnd != 0 {
                runtime.set_toast_banner_hwnd(0);
                runtime.unregister_own_hwnd(old_hwnd);
            }
        }
        self.window_handle = None;
        if !self.pending_show {
            self.last_placement = None;
            self.active_monitor = None;
            self.set_visible_flag(false);
        }
    }

    /// Updates the cached backdrop hide flag + DComp [`shell_compositor::BackdropStyle`] live.
    pub fn sync_backdrop_style(&mut self, runtime: &ShellRuntime) {
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        if let Some(surface) = self.surface.as_mut()
            && let Some(style) =
                runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::notification_banner())
        {
            surface.set_backdrop_style(style);
        }
        if self.visible_atomic.load(Ordering::Acquire) {
            self.present_live();
        }
    }

    /// Frame-locked DirectComposition `HostBackdrop` sync invoked from Rune's `.on_frame_drawn`.
    pub fn on_frame_drawn(&mut self, backdrop_disabled: bool) {
        self.reduce_transparency = backdrop_disabled;
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let dpi_scale = self
            .last_placement
            .map(|p| p.dpi_scale)
            .unwrap_or_else(|| surface.dpi_scale());
        let _ = surface.on_frame_drawn(
            &self.last_backdrop_rects_dip,
            TOAST_BANNER_DEFAULT_CORNER_RADIUS_DIP,
            dpi_scale,
            backdrop_disabled,
        );
    }

    /// Handles `ToastBannerCallbacks::on_rects_changed` emitted by `shell_ui::ToastBannerState`.
    pub fn on_rects_changed(
        &mut self,
        hit_rects_dip: &[[f32; 4]],
        backdrop_rects_dip: &[[f32; 4]],
        reduce_transparency: bool,
    ) {
        let was_empty = self.last_hit_rects_dip.is_empty() && self.last_backdrop_rects_dip.is_empty();
        self.reduce_transparency = reduce_transparency;
        self.last_hit_rects_dip = hit_rects_dip.to_vec();
        self.last_backdrop_rects_dip = backdrop_rects_dip.to_vec();

        if hit_rects_dip.is_empty() && backdrop_rects_dip.is_empty() {
            self.hide_surface();
            return;
        }
        if self.surface.is_some() {
            self.pending_show = false;
        }
        self.present_live();
        if was_empty && self.surface.as_ref().is_some_and(|s| s.is_visible()) {
            shell_win32::log_info(format!(
                "toast_banner presented {} card(s)",
                self.last_backdrop_rects_dip
                    .len()
                    .max(self.last_hit_rects_dip.len())
            ));
        }
    }

    /// Handles `ToastBannerCallbacks::on_visibility_changed` emitted by `shell_ui::ToastBannerState`.
    pub fn on_visibility_changed(&mut self, visible: bool) {
        if visible {
            self.set_visible_flag(true);
            if self.surface.is_none() {
                let monitor = *self.active_monitor.get_or_insert_with(get_cursor_monitor_info);
                let placement = compute_toast_banner_placement(
                    (TOAST_BANNER_WIDTH_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP),
                    MENUBAR_HEIGHT_DIP,
                    TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
                    TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
                    TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
                    monitor,
                );
                self.pending_show = true;
                self.last_placement = Some(placement);
                self.banner_handle
                    .set_position((placement.outer_window_rect_px.left, placement.outer_window_rect_px.top));
                self.banner_handle.show();
            } else {
                self.banner_handle.show();
                // Avoid calling `present_live()` while rects are still empty (before the
                // immediately following `on_rects_changed` callback), which would falsely hide.
                if !self.last_hit_rects_dip.is_empty() || !self.last_backdrop_rects_dip.is_empty() {
                    self.pending_show = false;
                    self.present_live();
                }
            }
        } else {
            self.hide_surface();
            if self.release_on_close {
                self.banner_handle.hide();
            }
        }
    }

    fn present_live(&mut self) {
        let content_size = estimate_content_size_from_rects(
            &self.last_backdrop_rects_dip,
            &self.last_hit_rects_dip,
            POPOVER_SHADOW_MARGIN_DIP,
        );
        if content_size.0 <= 0.0 || content_size.1 <= 0.0 {
            self.hide_surface();
            return;
        }

        let monitor = *self.active_monitor.get_or_insert_with(get_cursor_monitor_info);
        let placement = compute_toast_banner_placement(
            content_size,
            MENUBAR_HEIGHT_DIP,
            TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
            TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
            TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
            monitor,
        );
        self.last_placement = Some(placement);

        if let Some(wh) = &self.window_handle {
            wh.resize_instant(placement.outer_window_size_dip);
            wh.set_position((
                placement.outer_window_rect_px.left,
                placement.outer_window_rect_px.top,
            ));
        }

        if let Some(surface) = self.surface.as_mut() {
            if let Err(err) = surface.present_or_hide(
                placement,
                &self.last_hit_rects_dip,
                self.reduce_transparency,
            ) {
                shell_win32::log_warn(format!("toast_banner present_or_hide failed: {err}"));
            } else {
                let now_visible = surface.is_visible();
                self.set_visible_flag(now_visible);
            }
        } else {
            self.pending_show = true;
            self.banner_handle
                .set_position((placement.outer_window_rect_px.left, placement.outer_window_rect_px.top));
            self.banner_handle.show();
        }
    }

    fn hide_surface(&mut self) {
        self.pending_show = false;
        self.set_visible_flag(false);
        self.active_monitor = None;
        self.last_placement = None;
        self.last_hit_rects_dip.clear();
        self.last_backdrop_rects_dip.clear();
        if let Some(surface) = self.surface.as_mut() {
            let _ = surface.hide();
        }
    }

    /// Returns the anchor screen coordinate `(x_px, y_px)` for tray balloon callback messages.
    pub fn balloon_anchor_px(&self) -> (i32, i32) {
        self.last_placement
            .map(|p| (p.content_rect_px.left, p.content_rect_px.top))
            .unwrap_or_else(|| {
                let mon = get_cursor_monitor_info();
                (mon.work_area_px.right - 360, mon.work_area_px.top + 40)
            })
    }

    /// Prepares controller-side placement & visibility flags before waking a windowless or live
    /// banner surface from [`Self::submit_banner`]. Returns the initial outer pixel position to
    /// pass to `banner_handle.set_position(...)` when no HWND is attached yet.
    fn prepare_wake_for_submit(&mut self) -> Option<(i32, i32)> {
        if self.surface.is_none() {
            let monitor = *self
                .active_monitor
                .get_or_insert_with(get_cursor_monitor_info);
            let placement = compute_toast_banner_placement(
                (TOAST_BANNER_WIDTH_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP),
                MENUBAR_HEIGHT_DIP,
                TOAST_BANNER_DEFAULT_MARGIN_RIGHT_DIP,
                TOAST_BANNER_DEFAULT_TOP_GAP_DIP,
                TOAST_BANNER_DEFAULT_SHADOW_MARGIN_DIP,
                monitor,
            );
            self.pending_show = true;
            self.last_placement = Some(placement);
            self.set_visible_flag(true);
            Some((
                placement.outer_window_rect_px.left,
                placement.outer_window_rect_px.top,
            ))
        } else {
            if self.surface.as_ref().is_some_and(|s| !s.is_visible()) {
                self.pending_show = true;
            }
            self.set_visible_flag(true);
            None
        }
    }

    /// Submits an incoming notification payload under `policy` (`3.3` gating) onto the Rune UI
    /// thread without ever blocking the caller.
    ///
    /// Mirrors [`super::VolumeHudController::show`]: because the toast banner window uses
    /// `.windowless().release_gpu_when_closed()`, controller-side `set_position` + `show()` is
    /// issued immediately after queuing `banner_handle.update(...)` whenever the banner should
    /// appear so Rune creates the HWND and drains the queued `push_with_policy` update.
    pub fn submit_banner(
        controller: &Arc<Mutex<Self>>,
        runtime: &ShellRuntime,
        input: ToastBannerInput,
        policy: ToastPresentationPolicy,
        tray_balloon: Option<TrayBalloonCallbackTarget>,
    ) {
        let decision = policy.evaluate();
        let is_empty_body = input.body.trim().is_empty();
        // Fast 0-wakeup skip when suppressed and not an empty-body withdrawal signal.
        if !decision.should_show_banner() && !is_empty_body {
            return;
        }
        let should_wake = decision.should_show_banner() && !is_empty_body;

        let locale = runtime.locale();
        let dark = runtime.effective_dark_theme();
        let cfg = runtime.current_motion_config();
        let rm = runtime.effective_reduce_motion();
        let rt_flag = runtime.effective_reduce_transparency();
        let bd_disabled = runtime.effective_backdrop_disabled();
        let ui_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let bd_style =
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::notification_banner());
        let now_unix = current_unix_secs();

        let (banner_handle, anchor_px, wake_position, should_dispatch_update) = {
            let mut ctrl = controller.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.reduce_transparency = bd_disabled;
            if let (Some(surface), Some(style)) = (ctrl.surface.as_mut(), bd_style) {
                surface.set_backdrop_style(style);
            }
            let (wake_pos, dispatch) = if should_wake {
                // Anchor fresh banner stacks on whichever monitor currently holds the mouse cursor.
                if !ctrl.visible_atomic.load(Ordering::Acquire) {
                    ctrl.active_monitor = Some(get_cursor_monitor_info());
                }
                (ctrl.prepare_wake_for_submit(), true)
            } else {
                // Empty-body withdrawal only needs an update when a surface or active stack exists.
                let active = ctrl.surface.is_some()
                    || ctrl.pending_show
                    || ctrl.visible_atomic.load(Ordering::Acquire);
                (None, active)
            };
            let anchor = ctrl.balloon_anchor_px();
            (ctrl.banner_handle.clone(), anchor, wake_pos, dispatch)
        };

        if !should_dispatch_update {
            return;
        }

        banner_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_dark(dark);
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
            state.set_glass_effect_style(ui_glass);
            state.set_now_unix_secs(now_unix);
            let (_, outcome) = state.push_with_policy(input, policy);
            if let Some(ref target) = tray_balloon
                && matches!(
                    outcome,
                    Some(
                        ToastPushOutcome::Inserted { .. }
                            | ToastPushOutcome::UpdatedInPlace { .. }
                    )
                )
            {
                let _ = post_balloon_show(target, anchor_px);
            }
        });

        if should_wake {
            if let Some(pos) = wake_position {
                banner_handle.set_position(pos);
            }
            banner_handle.show();
        }
    }
}

/// Builds the full [`ToastBannerCallbacks`] suite connecting `ToastBannerState` clicks, dismisses,
/// expiry, geometry rects, and visibility changes to `ToastBannerController`, `ShellRuntime`, and
/// `wpn::{activate, balloon}`.
pub fn build_toast_banner_callbacks(
    runtime: Arc<ShellRuntime>,
    controller: Arc<Mutex<ToastBannerController>>,
) -> ToastBannerCallbacks {
    let rt_act = Arc::clone(&runtime);
    let ctrl_act = Arc::clone(&controller);
    let on_activate = Arc::new(move |id: u32| {
        if let Some(notif) = rt_act.lookup_wpn_notification(id) {
            if let Some(ref target) = notif.tray_balloon {
                let anchor = ctrl_act
                    .lock()
                    .map(|c| c.balloon_anchor_px())
                    .unwrap_or((0, 0));
                let _ = post_balloon_user_click(target, anchor);
            } else {
                activate_notification_async(ActivationTarget::from_notification(&notif));
            }
        }
        rt_act.dismiss_notification(id);
    });

    let rt_dis = Arc::clone(&runtime);
    let on_dismiss = Arc::new(move |id: u32| {
        if let Some(notif) = rt_dis.lookup_wpn_notification(id)
            && let Some(ref target) = notif.tray_balloon
        {
            let _ = post_balloon_event(target, NIN_BALLOONTIMEOUT, (0, 0));
        }
    });

    let rt_exp = Arc::clone(&runtime);
    let on_expired = Arc::new(move |id: u32| {
        if let Some(notif) = rt_exp.lookup_wpn_notification(id)
            && let Some(ref target) = notif.tray_balloon
        {
            let _ = post_balloon_event(target, NIN_BALLOONTIMEOUT, (0, 0));
        }
    });

    let rt_rects = Arc::clone(&runtime);
    let ctrl_rects = Arc::clone(&controller);
    let on_rects_changed = Arc::new(move |hit_rects: &[[f32; 4]], backdrop_rects: &[[f32; 4]]| {
        let bd_disabled = rt_rects.effective_backdrop_disabled();
        if let Ok(mut ctrl) = ctrl_rects.lock() {
            ctrl.on_rects_changed(hit_rects, backdrop_rects, bd_disabled);
        }
    });

    let ctrl_vis = Arc::clone(&controller);
    let on_visibility_changed = Arc::new(move |visible: bool| {
        if let Ok(mut ctrl) = ctrl_vis.lock() {
            ctrl.on_visibility_changed(visible);
        }
    });

    ToastBannerCallbacks {
        on_activate: Some(on_activate),
        on_dismiss: Some(on_dismiss),
        on_expired: Some(on_expired),
        on_rects_changed: Some(on_rects_changed),
        on_visibility_changed: Some(on_visibility_changed),
    }
}

/// Processes a single incoming [`WpnEvent`] off the UI thread (invoked by `WpnServiceHandle`'s
/// dispatch thread):
/// 1. Hydrates `48×48` RGBA icon off the UI thread (`wpn_notification_to_system_item_on_mta`).
/// 2. Updates shell-owned Notification Center history & Dock unread red badges (0 SQLite polling).
/// 3. Refreshes Notification Center popover in-place if open.
/// 4. Evaluates 3.3 presentation gating (`QUNS 3/4` + DND + `user_originally_disabled`) and pushes
///    to `ToastBannerController` when eligible.
pub fn handle_incoming_wpn_event(
    event: WpnEvent,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    toast_banner: Option<&Arc<Mutex<ToastBannerController>>>,
    removed_from_native: bool,
) {
    match &event {
        WpnEvent::Added(notif) | WpnEvent::Updated(notif) => {
            let sys_item = wpn_notification_to_system_item_on_mta(notif);
            let icon_rgba = sys_item
                .icon_rgba
                .as_ref()
                .and_then(|(w, h, px)| RgbaImage::new(*w, *h, px.clone()))
                .or_else(|| runtime.resolve_notification_fallback_icon(&sys_item));

            let _snap = runtime.apply_wpn_event(&event, Some(sys_item), removed_from_native);
            refresh_notification_center_if_open(runtime, popovers);

            if let Some(ctrl) = toast_banner {
                let quns = query_user_notification_state();
                let policy = ToastPresentationPolicy::from_quns(
                    runtime.is_do_not_disturb(),
                    runtime.wpn_user_originally_disabled(),
                    quns,
                );
                let input = build_toast_banner_input(notif, icon_rgba);
                ToastBannerController::submit_banner(
                    ctrl,
                    runtime,
                    input,
                    policy,
                    notif.tray_balloon.clone(),
                );
            }
        }
        WpnEvent::Deleted(id_opt) => {
            let _snap = runtime.apply_wpn_event(&event, None, removed_from_native);
            refresh_notification_center_if_open(runtime, popovers);

            if let Some(id) = *id_opt {
                runtime.update_toast_banner(move |state| {
                    let _ = state.dismiss_by_id(id);
                });
            }
        }
    }
}

/// Monotonic synthetic ID generator for tray balloon notifications (kept in the high `0x4000_0000`
/// range so synthetic balloon IDs never collide with native Windows WPN database row IDs).
static NEXT_TRAY_BALLOON_ID: AtomicU32 = AtomicU32::new(0x4000_0001);

fn allocate_tray_balloon_id() -> u32 {
    let raw = NEXT_TRAY_BALLOON_ID.fetch_add(1, Ordering::Relaxed);
    if raw < 0x4000_0000 {
        0x4000_0001
    } else {
        raw
    }
}

/// Converts a [`ShellTrayBalloonEvent`] received from `tray-readonly-tap` into a
/// [`TrayBalloonAction`] via `os_services::wpn::balloon::convert_tray_balloon`.
pub fn convert_shell_tray_balloon_event(
    event: &ShellTrayBalloonEvent,
    synthetic_id: u32,
) -> TrayBalloonAction {
    let balloon = TrayBalloon {
        id: synthetic_id,
        owner_hwnd: event.owner_hwnd,
        uid: event.uid,
        callback_message: event.callback_message,
        protocol_version: event.protocol_version,
        exe_name: event.exe_name.clone(),
        app_name: None,
        title: event.title.clone(),
        body: event.body.clone(),
        info_flags: event.info_flags,
        arrival_time: 0,
    };
    convert_tray_balloon(&balloon)
}

/// Handles a live `Shell_NotifyIconW(NIF_INFO)` balloon notification (or empty-body withdrawal)
/// emitted by `TrayTracker` / `tray_tap.dll`:
/// - Non-empty `body`: writes to Notification Center and submits to [`ToastBannerController`]
///   (which fires `NIN_BALLOONSHOW` on presentation, `NIN_BALLOONUSERCLICK` on click, and
///   `NIN_BALLOONTIMEOUT` on close/expiry).
/// - Empty `body`: immediately withdraws any active banner card matching `(aumid, tag)` and
///   clears matching balloon items from Notification Center.
pub fn handle_incoming_tray_balloon(
    event: ShellTrayBalloonEvent,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    toast_banner: Option<&Arc<Mutex<ToastBannerController>>>,
) {
    let synthetic_id = allocate_tray_balloon_id();
    match convert_shell_tray_balloon_event(&event, synthetic_id) {
        TrayBalloonAction::Show(notif) => {
            let mut sys_item = wpn_notification_to_system_item_on_mta(&notif);
            if let Some((w, h, px)) = event.icon_rgba {
                sys_item.icon_rgba = Some((w, h, px));
            }
            let icon_rgba = sys_item
                .icon_rgba
                .as_ref()
                .and_then(|(w, h, px)| RgbaImage::new(*w, *h, px.clone()))
                .or_else(|| runtime.resolve_notification_fallback_icon(&sys_item));

            let added_ev = WpnEvent::Added((*notif).clone());
            let _snap = runtime.apply_wpn_event(&added_ev, Some(sys_item), false);
            refresh_notification_center_if_open(runtime, popovers);

            if let Some(ctrl) = toast_banner {
                let quns = query_user_notification_state();
                let policy = ToastPresentationPolicy::from_quns(
                    runtime.is_do_not_disturb(),
                    runtime.wpn_user_originally_disabled(),
                    quns,
                );
                let input = build_toast_banner_input(&notif, icon_rgba);
                ToastBannerController::submit_banner(
                    ctrl,
                    runtime,
                    input,
                    policy,
                    notif.tray_balloon.clone(),
                );
            }
        }
        TrayBalloonAction::Withdraw { aumid, tag, .. } => {
            let aumid_banner = aumid.clone();
            let tag_banner = tag.clone();
            runtime.update_toast_banner(move |state| {
                let _ = state.dismiss_by_tag(&aumid_banner, &tag_banner);
            });
            let matching_ids = runtime.find_wpn_notification_ids_by_tag(&aumid, &tag);
            for id in matching_ids {
                runtime.dismiss_notification(id);
            }
            refresh_notification_center_if_open(runtime, popovers);
        }
    }
}

#[cfg(test)]
mod tests;
