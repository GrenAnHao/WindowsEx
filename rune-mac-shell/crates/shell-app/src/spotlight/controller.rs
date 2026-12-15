// `SpotlightController` struct definition, Win32 HWND hooks, icon hydration, locale refresh, and close plans.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, FocusDismissSubclass, HostBackdropController, MenuSurfaceSubclass,
    configure_spotlight_window, get_hwnd_dpi_scale, hide_overlay_window,
};
use shell_ui::{
    POPOVER_SHADOW_MARGIN_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, UiLocale,
};
use shell_win32::{ComGuard, DisplayDescriptor, MonitorTopology, SpotlightEntry};

use crate::state::{ShellRuntime, should_load_uwp_logo_on_mta};
use crate::watchdog::{UiStage, enter_ui_stage};

use super::placement::{
    SpotlightPlacementPx, compute_spotlight_placement_for_monitor, exact_spotlight_height_dip,
    query_display_descriptor_for_hmonitor, resolve_runtime_target_monitor,
};
use super::search::compute_ranked_entries;
use super::window_plan::{
    SpotlightHidePlan, SpotlightPresentPlan, execute_hide_plan, execute_present_plan,
};
/// Live Win32 compositor, focus-dismiss subclass, multi-monitor tracker, and result cache for
/// `SpotlightWindow`.
///
/// In live mode (`release_on_close = true`), `SpotlightWindow` uses Rune's
/// `.windowless().release_gpu_when_closed()` so zero SwapChain/Renderer/HostBackdrop or
/// temporary `64x64` search icon textures sit in memory while Spotlight is closed.
pub struct SpotlightController {
    pub(super) window_handle: Option<WindowHandle>,
    pub(super) hwnd: isize,
    pub(super) dpi_scale: f32,
    pub(super) active_monitor: Option<isize>,
    pub(super) active_descriptor: Option<DisplayDescriptor>,
    pub(super) last_placement: Option<SpotlightPlacementPx>,
    pub(super) surface_subclass: Option<MenuSurfaceSubclass>,
    pub(super) backdrop: Option<HostBackdropController>,
    pub(super) focus_subclass: Option<FocusDismissSubclass>,
    pub(super) is_open: bool,
    pub(super) is_open_flag: Arc<AtomicBool>,
    pub(super) reduce_transparency: bool,
    pub(super) desired_backdrop_style: Option<BackdropStyle>,
    pub(super) query_gen: Arc<AtomicU64>,
    pub(super) release_on_close: bool,
    pub(super) pending_open_height_dip: Option<f32>,
    pub(super) last_height_dip: f32,
    pub(super) last_query: String,
    pub(super) last_calc: Option<String>,
    pub(super) current_entries: Vec<SpotlightEntry>,
}

impl SpotlightController {
    pub fn new(release_on_close: bool) -> Self {
        Self {
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            active_monitor: None,
            active_descriptor: None,
            last_placement: None,
            surface_subclass: None,
            backdrop: None,
            focus_subclass: None,
            is_open: false,
            is_open_flag: Arc::new(AtomicBool::new(false)),
            reduce_transparency: false,
            desired_backdrop_style: None,
            query_gen: Arc::new(AtomicU64::new(0)),
            release_on_close,
            pending_open_height_dip: None,
            last_height_dip: SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0,
            last_query: String::new(),
            last_calc: None,
            current_entries: Vec::new(),
        }
    }

    /// Clones the Rune `WindowHandle` and raw HWND for UI-thread scale resynchronization.
    pub(crate) fn window_handle_and_hwnd(&self) -> (Option<WindowHandle>, isize) {
        (self.window_handle.clone(), self.hwnd)
    }

    /// Returns the Win32 `HMONITOR` currently hosting an open Spotlight window, if any.
    #[allow(dead_code)]
    #[inline]
    pub fn active_monitor(&self) -> Option<isize> {
        self.active_monitor
    }

    /// Returns the full [`DisplayDescriptor`] currently hosting Spotlight, if any.
    #[allow(dead_code)]
    #[inline]
    pub fn active_descriptor(&self) -> Option<DisplayDescriptor> {
        self.active_descriptor
    }

    /// Returns the most recently computed [`SpotlightPlacementPx`] while Spotlight is open.
    #[allow(dead_code)]
    #[inline]
    pub fn last_placement(&self) -> Option<SpotlightPlacementPx> {
        self.last_placement
    }

    pub(super) fn set_open_state(&mut self, open: bool) {
        self.is_open = open;
        self.is_open_flag.store(open, Ordering::Release);
    }

    #[inline]
    pub(super) fn shadow_margin_dip(&self) -> f32 {
        if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        }
    }

    pub(super) fn resolved_active_descriptor(&self, runtime: &ShellRuntime) -> DisplayDescriptor {
        if let Some(desc) = self.active_descriptor {
            if desc.hmonitor != 0 {
                if !runtime.is_headless {
                    let live = MonitorTopology::enumerate_live();
                    if let Some(&fresh) = live.find_by_hmonitor(desc.hmonitor) {
                        return fresh;
                    }
                    if let Some(fresh) = query_display_descriptor_for_hmonitor(desc.hmonitor) {
                        return fresh;
                    }
                } else if let Some(&fresh) = runtime
                    .current_monitor_topology()
                    .find_by_hmonitor(desc.hmonitor)
                {
                    return fresh;
                }
            }
            return desc;
        }
        resolve_runtime_target_monitor(self.active_monitor, runtime)
    }

    pub(super) fn spawn_miss_icon_loader(
        &self,
        expected_gen: u64,
        entries: Vec<SpotlightEntry>,
        misses: Vec<(String, SpotlightEntry)>,
        calc: Option<String>,
        runtime: &Arc<ShellRuntime>,
    ) {
        if misses.is_empty() {
            return;
        }
        let mut uwp_misses = Vec::new();
        let mut sta_misses = Vec::new();
        for (cache_key, entry) in misses {
            if should_load_uwp_logo_on_mta(
                entry.aumid.as_deref(),
                entry.icon_path.as_deref(),
                entry.launch_path.as_deref(),
            ) {
                uwp_misses.push((cache_key, entry));
            } else {
                sta_misses.push((cache_key, entry));
            }
        }

        // Strict MTA vs STA separation: WinRT UWP `GetLogo` runs ONLY on MTA thread pool.
        if !uwp_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let rt = Arc::clone(runtime);
            let entries_mta = entries.clone();
            let calc_mta = calc.clone();
            crate::os_services::thread_pool::submit_mta(move || {
                if !rt.icon_store.extract_spotlight_uwp_miss_icons_on_mta(&uwp_misses) {
                    return;
                }
                if gen_ref.load(Ordering::Acquire) != expected_gen
                    || !open_ref.load(Ordering::Acquire)
                {
                    return;
                }
                let (updated_items, _) =
                    rt.icon_store.build_spotlight_items_cached_only(&entries_mta);
                rt.spotlight_handle.update(move |state, _| {
                    if gen_ref.load(Ordering::Acquire) == expected_gen
                        && open_ref.load(Ordering::Acquire)
                    {
                        state.set_results(updated_items, calc_mta);
                    }
                });
            });
        }

        // Classic `.lnk` / `.exe` / HWND icons stay strictly on a dedicated STA thread.
        if !sta_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let rt = Arc::clone(runtime);
            thread::Builder::new()
                .name("shell-spotlight-icons".into())
                .spawn(move || {
                    let _com = ComGuard::init_sta();
                    if !rt.icon_store.extract_spotlight_miss_icons(&sta_misses) {
                        return;
                    }
                    if gen_ref.load(Ordering::Acquire) != expected_gen
                        || !open_ref.load(Ordering::Acquire)
                    {
                        return;
                    }
                    let (updated_items, _) =
                        rt.icon_store.build_spotlight_items_cached_only(&entries);
                    rt.spotlight_handle.update(move |state, _| {
                        if gen_ref.load(Ordering::Acquire) == expected_gen
                            && open_ref.load(Ordering::Acquire)
                        {
                            state.set_results(updated_items, calc);
                        }
                    });
                })
                .ok();
        }
    }

    pub(super) fn install_window_hooks(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.register_own_hwnd(hwnd);
        runtime.set_spotlight_hwnd(hwnd);

        if let Err(err) = configure_spotlight_window(hwnd) {
            eprintln!("[shell-app] Spotlight configure_spotlight_window failed: {err}");
        }
        match MenuSurfaceSubclass::install(hwnd, true, None, None) {
            Ok(sub) => self.surface_subclass = Some(sub),
            Err(err) => eprintln!("[shell-app] Spotlight MenuSurfaceSubclass failed: {err}"),
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);

        let init_style = runtime
            .resolved_backdrop_style(BackdropStyle::popover())
            .unwrap_or_else(BackdropStyle::popover);
        match HostBackdropController::attach_with_style(hwnd, init_style) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Spotlight HostBackdrop fell back to raw HostBackdropBrush"
                    );
                }
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Spotlight HostBackdropController failed: {err}"),
        }

        let self_weak = Arc::downgrade(self_arc);
        let rt_weak = Arc::downgrade(runtime);
        let on_focus_lost = Arc::new(move || {
            let Some(rt_ui) = rt_weak.upgrade() else {
                return;
            };
            let weak_ui = self_weak.clone();
            let rt_for_cb = Arc::clone(&rt_ui);
            rt_ui.spotlight_handle.update(move |state, _| {
                if let Some(ctrl_arc) = weak_ui.upgrade() {
                    Self::close_if_open_with_state(&ctrl_arc, state, &rt_for_cb);
                }
            });
        });

        match FocusDismissSubclass::install(hwnd, on_focus_lost) {
            Ok(sub) => {
                sub.set_enabled(false);
                self.focus_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] Spotlight FocusDismissSubclass failed: {err}"),
        }
    }

    pub(super) fn prepare_present_plan(
        &mut self,
        target: DisplayDescriptor,
        height_dip: f32,
        err_ctx: &'static str,
    ) -> Option<SpotlightPresentPlan> {
        let placement = compute_spotlight_placement_for_monitor(
            (SPOTLIGHT_WIDTH_DIP, height_dip),
            self.shadow_margin_dip(),
            target,
        );
        self.active_monitor = Some(target.hmonitor);
        self.active_descriptor = Some(target);
        self.dpi_scale = placement.dpi_scale;
        self.last_height_dip = height_dip;
        self.last_placement = Some(placement);

        if self.hwnd == 0 {
            return None;
        }

        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_paint_suppressed(false);
            if self.release_on_close {
                sub.set_interactive_client_rect(Some(placement.inner_card_client_rect_px));
            } else {
                sub.set_interactive_client_rect(None);
            }
        }

        let pending_dpi_slot = self
            .surface_subclass
            .as_ref()
            .map(MenuSurfaceSubclass::pending_dpi_slot);

        Some(SpotlightPresentPlan {
            hwnd: self.hwnd,
            window_handle: self.window_handle.clone(),
            pending_dpi_slot,
            placement,
            release_on_close: self.release_on_close,
            reduce_transparency: self.reduce_transparency,
            desired_backdrop_style: self.desired_backdrop_style,
            backdrop: self.backdrop.take(),
            err_ctx,
        })
    }

    pub(super) fn finish_present_plan(
        &mut self,
        plan_hwnd: isize,
        backdrop: Option<HostBackdropController>,
        ok: bool,
        mark_open: bool,
    ) {
        if self.hwnd != plan_hwnd {
            return;
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            let _ = sub.take_pending_dpi_change();
            let _ = sub.take_pending_geometry_change();
        }
        self.backdrop = backdrop;
        if ok && mark_open {
            self.set_open_state(true);
        }
        if self.is_open
            && let Some(sub) = self.focus_subclass.as_ref()
        {
            sub.set_enabled(true);
        }
    }

    pub(super) fn finish_hide_plan(&mut self, plan_hwnd: isize, backdrop: Option<HostBackdropController>) {
        if self.hwnd == plan_hwnd {
            self.backdrop = backdrop;
        }
    }

    /// Lock-free variant of [`Self::attach_hwnd`]: drops `Mutex<SpotlightController>` BEFORE
    /// executing atomic `SetWindowPos` / `sync_window_dpi_scale` / `hide_overlay_window`.
    #[allow(dead_code)]
    pub fn attach_hwnd_arc(
        spotlight: &Arc<Mutex<Self>>,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
    ) {
        enum PostAttach {
            Present(SpotlightPresentPlan),
            HideStale(SpotlightHidePlan, bool),
            None,
        }

        let post = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.install_window_hooks(handle, hwnd, runtime, spotlight);
            if let Some(height_dip) = ctrl.pending_open_height_dip.take() {
                let target = ctrl.resolved_active_descriptor(runtime);
                match ctrl.prepare_present_plan(target, height_dip, "show_spotlight_window failed")
                {
                    Some(plan) => PostAttach::Present(plan),
                    None => PostAttach::None,
                }
            } else if !ctrl.is_open {
                if let Some(sub) = ctrl.surface_subclass.as_ref() {
                    sub.set_paint_suppressed(true);
                }
                let plan = SpotlightHidePlan {
                    hwnd,
                    backdrop: ctrl.backdrop.take(),
                };
                PostAttach::HideStale(plan, ctrl.release_on_close)
            } else {
                PostAttach::None
            }
        };

        match post {
            PostAttach::Present(plan) => {
                let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                if let Ok(mut ctrl) = spotlight.lock() {
                    ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                }
            }
            PostAttach::HideStale(plan, release_on_close) => {
                let (plan_hwnd, backdrop) = execute_hide_plan(plan);
                if let Ok(mut ctrl) = spotlight.lock() {
                    ctrl.finish_hide_plan(plan_hwnd, backdrop);
                }
                if release_on_close {
                    runtime.spotlight_handle.hide();
                }
            }
            PostAttach::None => {}
        }
    }

    /// Configures a newly created (or lazily recreated) `SpotlightWindow` HWND (focusable),
    /// attaches `HostBackdropController` with `BackdropStyle::popover()`, installs
    /// `FocusDismissSubclass`, and completes any pending open request.
    #[allow(dead_code)]
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.install_window_hooks(handle, hwnd, runtime, self_arc);

        if let Some(height_dip) = self.pending_open_height_dip.take() {
            let target = self.resolved_active_descriptor(runtime);
            self.show_on_descriptor(target, height_dip);
        } else if !self.is_open {
            // Stale creation: Spotlight closed before `Host::create` ran.
            if let Some(sub) = self.surface_subclass.as_ref() {
                sub.set_paint_suppressed(true);
            }
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.spotlight_handle.hide();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` drops the
    /// underlying Win32 HWND + DX12 SwapChain.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        let old_hwnd = self.hwnd;
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        self.focus_subclass = None;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        if !self.is_open {
            self.active_monitor = None;
            self.active_descriptor = None;
            self.last_placement = None;
        }
        if old_hwnd != 0 {
            runtime.set_spotlight_hwnd(0);
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Synchronizes an open Spotlight window's `HostBackdropController` immediately when OS
    /// `Reduce Transparency` toggles on or off.
    pub fn sync_reduce_transparency_backdrop(
        spotlight: &Arc<Mutex<Self>>,
        backdrop_disabled: bool,
        runtime: &ShellRuntime,
    ) {
        let plan_opt = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.reduce_transparency = backdrop_disabled;
            ctrl.desired_backdrop_style = runtime.resolved_backdrop_style(BackdropStyle::popover());
            if ctrl.is_open && ctrl.hwnd != 0 {
                let target = ctrl.resolved_active_descriptor(runtime);
                let height = ctrl
                    .last_height_dip
                    .max(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0);
                ctrl.prepare_present_plan(
                    target,
                    height,
                    "Spotlight reduce_transparency backdrop sync failed",
                )
            } else {
                None
            }
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
    }

    /// Lock-free variant of [`Self::refresh_locale`]: executes any dynamic height `SetWindowPos`
    /// completely outside `Mutex<SpotlightController>`.
    #[allow(dead_code)]
    pub fn refresh_locale_arc(
        spotlight: &Arc<Mutex<Self>>,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
    ) {
        let plan_opt = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_refresh_locale(locale, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
    }

    fn prepare_refresh_locale(
        &mut self,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightPresentPlan> {
        if !self.is_open {
            runtime.spotlight_handle.update(move |state, _| {
                state.set_locale(locale);
            });
            return None;
        }

        let query = self.last_query.clone();
        let (entries, calc) = compute_ranked_entries(&query, runtime);
        let new_height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();

        let calc_for_ui = calc.clone();
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_results(ui_items, calc_for_ui);
        });
        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        if self.hwnd != 0 && (new_height_dip - self.last_height_dip).abs() > 0.5 {
            let target = self.resolved_active_descriptor(runtime);
            self.prepare_present_plan(
                target,
                new_height_dip,
                "Spotlight resize show_spotlight_window failed",
            )
        } else {
            None
        }
    }

    /// Synchronizes `SpotlightState`'s locale and, if Spotlight is currently open, re-queries
    /// localized results and adjusts window height in-place on the active monitor.
    #[allow(dead_code)]
    pub fn refresh_locale(&mut self, locale: UiLocale, runtime: &Arc<ShellRuntime>) {
        if let Some(plan) = self.prepare_refresh_locale(locale, runtime) {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, false);
        }
    }

    pub(super) fn prepare_close_state(&mut self) -> (bool, Option<SpotlightHidePlan>) {
        let was_open = self.is_open || self.pending_open_height_dip.is_some() || self.hwnd != 0;
        self.set_open_state(false);
        self.active_monitor = None;
        self.active_descriptor = None;
        self.last_placement = None;
        self.query_gen.fetch_add(1, Ordering::AcqRel);
        self.pending_open_height_dip = None;
        self.last_query.clear();
        self.last_calc = None;
        self.current_entries.clear();
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_paint_suppressed(true);
        }
        let hide_plan = if was_open && self.hwnd != 0 {
            Some(SpotlightHidePlan {
                hwnd: self.hwnd,
                backdrop: self.backdrop.take(),
            })
        } else {
            None
        };
        (was_open, hide_plan)
    }

    pub(super) fn close_if_open_with_state(
        spotlight: &Arc<Mutex<Self>>,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let is_open = spotlight.lock().map(|c| c.is_open).unwrap_or(false);
        if is_open {
            Self::close_with_state_arc(spotlight, state, runtime);
        }
    }

    pub(super) fn close_with_state_arc(
        spotlight: &Arc<Mutex<Self>>,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let hide_plan = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_close_state().1
        };
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_hide_plan(plan_hwnd, backdrop);
            }
        }
        runtime.spotlight_handle.hide();
        state.close();
        runtime.icon_store.clear_spotlight_icons();
    }

    /// Lock-free variant of [`Self::close`]: drops `Mutex<SpotlightController>` BEFORE calling
    /// `hide_overlay_window` (`ShowWindow(SW_HIDE)`).
    pub fn close_arc(spotlight: &Arc<Mutex<Self>>, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (was_open, hide_plan) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_close_state()
        };
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_hide_plan(plan_hwnd, backdrop);
            }
        }
        if was_open {
            runtime.spotlight_handle.hide();
            runtime.spotlight_handle.update(|state, _| {
                state.close();
            });
            runtime.icon_store.clear_spotlight_icons();
        }
    }

    /// Hides Spotlight synchronously on the Rune UI thread when `SpotlightState` is borrowed,
    /// clearing temporary `64x64` Spotlight icon textures and releasing GPU surfaces in live mode.
    #[allow(dead_code)]
    pub fn close_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &ShellRuntime,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (_, hide_plan) = self.prepare_close_state();
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            self.finish_hide_plan(plan_hwnd, backdrop);
        }
        runtime.spotlight_handle.hide();
        state.close();
        runtime.icon_store.clear_spotlight_icons();
    }

    /// Hides Spotlight, releases temporary `64x64` search icons, and frees GPU surfaces in live mode.
    #[allow(dead_code)]
    pub fn close(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let (was_open, hide_plan) = self.prepare_close_state();
        if let Some(plan) = hide_plan {
            let (plan_hwnd, backdrop) = execute_hide_plan(plan);
            self.finish_hide_plan(plan_hwnd, backdrop);
        }
        if was_open {
            runtime.spotlight_handle.hide();
            runtime.spotlight_handle.update(|state, _| {
                state.close();
            });
            runtime.icon_store.clear_spotlight_icons();
        }
    }
}
