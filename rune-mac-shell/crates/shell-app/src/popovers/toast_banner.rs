//! Floating top-right desktop Toast Notification Banner window controller (Tasks 3.3 & 3.4).
//!
//! Bridges `shell_app::os_services::wpn` (`WpnEvent`, `activate`, `balloon`, `SHQueryUserNotificationState`),
//! `shell_ui::toast_banner` (`ToastBannerState`, `ToastPresentationPolicy`), and
//! `shell_compositor::toast_banner` (`ToastBannerSurfaceController`).

use std::sync::atomic::{AtomicBool, Ordering};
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

use crate::os_services::wpn::{
    ActivationTarget, NIN_BALLOONTIMEOUT, TrayBalloonCallbackTarget, WpnEvent, WpnNotification,
    activate_notification_async, post_balloon_event, post_balloon_show, post_balloon_user_click,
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

        let banner_for_leave = self.banner_handle.clone();
        let event_hook: shell_compositor::DockSurfaceEventHook = Arc::new(move |ev| {
            if matches!(ev, DockSurfaceEvent::PointerLeave) {
                banner_for_leave.update(|state, _| {
                    state.clear_all_hover();
                });
            }
        });

        match ToastBannerSurfaceController::attach_with_event_hook(hwnd, Some(event_hook)) {
            Ok(surface) => {
                self.surface = Some(surface);
            }
            Err(err) => {
                shell_win32::log_warn(format!(
                    "toast_banner attach_with_event_hook failed: {err}"
                ));
                self.surface = None;
            }
        }

        self.reduce_transparency = runtime.effective_reduce_transparency();
        if !self.last_hit_rects_dip.is_empty() || !self.last_backdrop_rects_dip.is_empty() {
            self.pending_show = false;
            self.present_live();
        } else if !self.pending_show {
            self.hide_surface();
        }
    }

    /// Tears down the compositor surface when Rune releases the windowless HWND.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        if let Some(surface) = self.surface.take() {
            let old_hwnd = surface.hwnd();
            drop(surface);
            if old_hwnd != 0 {
                runtime.unregister_own_hwnd(old_hwnd);
            }
        }
        self.window_handle = None;
        self.last_placement = None;
        self.active_monitor = None;
        self.set_visible_flag(false);
    }

    /// Frame-locked DirectComposition `HostBackdrop` sync invoked from Rune's `.on_frame_drawn`.
    pub fn on_frame_drawn(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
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
            reduce_transparency,
        );
    }

    /// Handles `ToastBannerCallbacks::on_rects_changed` emitted by `shell_ui::ToastBannerState`.
    pub fn on_rects_changed(
        &mut self,
        hit_rects_dip: &[[f32; 4]],
        backdrop_rects_dip: &[[f32; 4]],
        reduce_transparency: bool,
    ) {
        self.reduce_transparency = reduce_transparency;
        self.last_hit_rects_dip = hit_rects_dip.to_vec();
        self.last_backdrop_rects_dip = backdrop_rects_dip.to_vec();

        if hit_rects_dip.is_empty() && backdrop_rects_dip.is_empty() {
            self.hide_surface();
            return;
        }
        self.present_live();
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
                self.present_live();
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

    /// Submits an incoming notification payload under `policy` (`3.3` gating) onto the Rune UI
    /// thread without ever blocking the caller.
    pub fn submit_banner(
        controller: &Arc<Mutex<Self>>,
        runtime: &ShellRuntime,
        input: ToastBannerInput,
        policy: ToastPresentationPolicy,
        tray_balloon: Option<TrayBalloonCallbackTarget>,
    ) {
        let decision = policy.evaluate();
        // Fast 0-wakeup skip when suppressed and not an empty-body withdrawal signal.
        if !decision.should_show_banner() && !input.body.trim().is_empty() {
            return;
        }

        let locale = runtime.locale();
        let dark = runtime.effective_dark_theme();
        let cfg = runtime.current_motion_config();
        let rm = runtime.effective_reduce_motion();
        let rt_flag = runtime.effective_reduce_transparency();
        let now_unix = current_unix_secs();

        let (banner_handle, anchor_px) = {
            let mut ctrl = controller.lock().unwrap_or_else(|e| e.into_inner());
            ctrl.reduce_transparency = rt_flag;
            // Anchor fresh banner stacks on whichever monitor currently holds the mouse cursor.
            if !ctrl.visible_atomic.load(Ordering::Acquire) {
                ctrl.active_monitor = Some(get_cursor_monitor_info());
            }
            let anchor = ctrl.balloon_anchor_px();
            (ctrl.banner_handle.clone(), anchor)
        };

        banner_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_dark(dark);
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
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
        let rt_flag = rt_rects.effective_reduce_transparency();
        if let Ok(mut ctrl) = ctrl_rects.lock() {
            ctrl.on_rects_changed(hit_rects, backdrop_rects, rt_flag);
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
        on_dismiss: None,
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

#[cfg(test)]
mod tests {
    use shell_ui::{ToastPresentationDecision, ToastSuppressionReason};

    use super::*;

    #[test]
    fn policy_gating_blocks_quns_3_4_dnd_and_user_disabled_and_allows_normal() {
        // QUNS 3 (D3D exclusive fullscreen) & QUNS 4 (Presentation Mode) suppress banner.
        assert_eq!(
            evaluate_toast_presentation_policy(false, false, 3),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
        assert_eq!(
            evaluate_toast_presentation_policy(false, false, 4),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );

        // Do Not Disturb suppresses banner even when QUNS == 5 (normal).
        assert_eq!(
            evaluate_toast_presentation_policy(true, false, 5),
            ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
        );

        // Pre-takeover user disabled native toasts suppresses banner.
        assert_eq!(
            evaluate_toast_presentation_policy(false, true, 5),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::UserOriginallyDisabled
            )
        );

        // Normal desktop with DND off and native toasts enabled shows banner.
        assert_eq!(
            evaluate_toast_presentation_policy(false, false, 5),
            ToastPresentationDecision::ShowBannerAndStore
        );
    }

    #[test]
    fn reduce_motion_and_policy_integrate_with_toast_banner_state() {
        let mut state = ToastBannerState::default();
        state.set_reduce_motion(true);
        assert!(state.effective_reduce_motion());

        let notif = WpnNotification {
            id: 404,
            aumid: "com.tinyspeck.slackdesktop".into(),
            app_name: "Slack".into(),
            title: "Build Finished".into(),
            body: "Release artifact ready".into(),
            tag: "build".into(),
            arrival_unix_secs: 1_705_552_000,
            ..WpnNotification::default()
        };

        // Under QUNS == 3 (D3D fullscreen), banner is suppressed (not inserted).
        let (dec_fs, out_fs) = state.push_with_policy(
            build_toast_banner_input(&notif, None),
            ToastPresentationPolicy::from_quns(false, false, 3),
        );
        assert!(!dec_fs.should_show_banner());
        assert!(out_fs.is_none());
        assert!(state.is_empty());

        // Under QUNS == 5 (normal), banner is inserted and has zero horizontal slide under Reduce Motion.
        let (dec_ok, out_ok) = state.push_with_policy(
            build_toast_banner_input(&notif, None),
            ToastPresentationPolicy::from_quns(false, false, 5),
        );
        assert!(dec_ok.should_show_banner());
        assert!(matches!(out_ok, Some(ToastPushOutcome::Inserted { id: 404, .. })));
        assert_eq!(state.active_count(), 1);
        assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
    }
}
