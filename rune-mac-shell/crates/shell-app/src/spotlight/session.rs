// Spotlight trigger/open/relocate FSM, inline query updates, and entry resolution.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_ui::{SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP};
use shell_win32::{
    AppCategory, DisplayDescriptor, SpotlightEntry, SpotlightItemKind, builtin_commands_for_locale,
};

use crate::popovers::PopoverController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::controller::SpotlightController;
use super::placement::{
    SpotlightTriggerAction, compute_spotlight_placement_for_monitor,
    decide_spotlight_trigger_action, exact_spotlight_height_dip, resolve_runtime_target_monitor,
};
use super::search::compute_ranked_entries;
use super::window_plan::{SpotlightPresentPlan, execute_present_plan};

impl SpotlightController {    /// Monitor-aware, lock-free Spotlight trigger when `SpotlightState` is already borrowed
    /// inside `spotlight_handle.update(...)` (recommended for the global hotkey `Alt+Space` with
    /// `explicit_monitor = None`, or MenuBar click with `explicit_monitor = Some(hmonitor)`).
    ///
    /// Behavior:
    /// - Closed -> [`SpotlightTriggerAction::OpenOn`]: opens centered on the target display.
    /// - Open on a DIFFERENT monitor -> [`SpotlightTriggerAction::RelocateTo`]: seamlessly moves,
    ///   rescales for the target display's DPI, and re-focuses the search input without closing.
    /// - Open on the SAME monitor -> [`SpotlightTriggerAction::Close`]: toggles Spotlight closed.
    ///
    /// All Win32 `SetWindowPos`, `sync_window_dpi_scale`, and `ShowWindow(SW_HIDE)` calls execute
    /// strictly **outside** `Mutex<SpotlightController>` and `Mutex<PopoverController>`.
    #[allow(dead_code)]
    pub fn trigger_with_state(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let action = {
            let Ok(ctrl) = spotlight.lock() else {
                return SpotlightTriggerAction::Close;
            };
            decide_spotlight_trigger_action(ctrl.is_open, ctrl.active_monitor, target.hmonitor)
        };

        match action {
            SpotlightTriggerAction::Close => {
                Self::close_with_state_arc(spotlight, state, runtime);
                SpotlightTriggerAction::Close
            }
            SpotlightTriggerAction::OpenOn(_) => {
                runtime.close_apps_launcher();
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = {
                    let Ok(mut ctrl) = spotlight.lock() else {
                        return action;
                    };
                    if ctrl.hwnd == 0 && !ctrl.release_on_close {
                        return action;
                    }
                    ctrl.prepare_open_with_state(target, state, runtime)
                };
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                if let Some(pos) = pending_pos {
                    runtime.spotlight_handle.set_position(pos);
                    runtime.spotlight_handle.open();
                } else if let Some(plan) = plan_opt {
                    runtime.spotlight_handle.open();
                    let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                    if let Ok(mut ctrl) = spotlight.lock() {
                        ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                    }
                }
                action
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = {
                    let Ok(mut ctrl) = spotlight.lock() else {
                        return action;
                    };
                    ctrl.prepare_relocate_with_state(target, state, runtime)
                };
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                if let Some(pos) = pending_pos {
                    runtime.spotlight_handle.set_position(pos);
                    runtime.spotlight_handle.open();
                } else if let Some(plan) = plan_opt {
                    runtime.spotlight_handle.open();
                    let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
                    if let Ok(mut ctrl) = spotlight.lock() {
                        ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
                    }
                }
                action
            }
        }
    }

    /// Monitor-aware, lock-free Spotlight trigger for callers on the UI thread that do NOT hold
    /// `&mut SpotlightState` (e.g. clicking the Search icon on any primary or secondary `MenuBar`
    /// with `explicit_monitor = Some(ctx.monitor_id)`).
    ///
    /// Applies the full `OpenOn` / `RelocateTo` / `Close` state machine and executes all Win32
    /// `SetWindowPos` / `sync_window_dpi_scale` / `ShowWindow` calls strictly outside locks.
    #[allow(dead_code)]
    pub fn trigger_on_monitor(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let action = {
            let Ok(ctrl) = spotlight.lock() else {
                return SpotlightTriggerAction::Close;
            };
            decide_spotlight_trigger_action(ctrl.is_open, ctrl.active_monitor, target.hmonitor)
        };

        match action {
            SpotlightTriggerAction::Close => {
                Self::close_arc(spotlight, runtime);
                SpotlightTriggerAction::Close
            }
            SpotlightTriggerAction::OpenOn(_) => {
                Self::run_open_on_descriptor(spotlight, target, runtime, popovers);
                action
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                Self::run_relocate_to_descriptor(spotlight, target, runtime, popovers);
                action
            }
        }
    }

    /// Opens Spotlight on `explicit_monitor` (or cursor monitor when `None`), or seamlessly
    /// relocates/refocuses it there if already open 鈥?never closes on an explicit Open command
    /// such as the Workspace menu `"ws:spotlight"` item.
    #[allow(dead_code)]
    pub fn open_on_monitor(
        spotlight: &Arc<Mutex<Self>>,
        explicit_monitor: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) -> SpotlightTriggerAction {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(explicit_monitor, runtime);
        let was_open = spotlight.lock().map(|c| c.is_open).unwrap_or(false);
        if was_open {
            Self::run_relocate_to_descriptor(spotlight, target, runtime, popovers);
            SpotlightTriggerAction::RelocateTo(target.hmonitor)
        } else {
            Self::run_open_on_descriptor(spotlight, target, runtime, popovers);
            SpotlightTriggerAction::OpenOn(target.hmonitor)
        }
    }

    fn run_open_on_descriptor(
        spotlight: &Arc<Mutex<Self>>,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        runtime.close_apps_launcher();
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let (plan_opt, pending_pos) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            if ctrl.hwnd == 0 && !ctrl.release_on_close {
                return;
            }
            ctrl.prepare_open_async_state(target, runtime)
        };
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
            }
        }
    }

    fn run_relocate_to_descriptor(
        spotlight: &Arc<Mutex<Self>>,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let (plan_opt, pending_pos) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_relocate_async_state(target, runtime)
        };
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, true);
            }
        }
    }

    fn prepare_open_with_state(
        &mut self,
        target: DisplayDescriptor,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        self.last_query.clear();
        let (entries, calc) = compute_ranked_entries("", runtime);
        let height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();
        self.last_height_dip = height_dip;

        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let active_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        self.desired_backdrop_style =
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover());
        state.set_locale(runtime.locale());
        if !runtime.is_headless {
            state.dark = runtime.effective_dark_theme();
        }
        state.set_shadow_margin_dip(shadow_margin);
        state.set_motion_config(active_cfg);
        state.set_reduce_motion(active_rm);
        state.set_reduce_transparency(active_rt);
        state.set_glass_effect_style(active_glass);
        state.reset_for_open();
        state.set_results(ui_items, calc.clone());

        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_relocate_with_state(
        &mut self,
        target: DisplayDescriptor,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let active_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        self.desired_backdrop_style =
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover());

        state.set_locale(runtime.locale());
        if !runtime.is_headless {
            state.dark = runtime.effective_dark_theme();
        }
        state.set_shadow_margin_dip(shadow_margin);
        state.set_motion_config(active_cfg);
        state.set_reduce_motion(active_rm);
        state.set_reduce_transparency(active_rt);
        state.set_glass_effect_style(active_glass);
        state.is_open = true;
        state.query.focused = true;

        let height_dip = self.last_height_dip.max(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0);
        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_open_async_state(
        &mut self,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        self.last_query.clear();
        let locale = runtime.locale();
        let (entries, calc) = compute_ranked_entries("", runtime);
        let height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();
        self.last_height_dip = height_dip;

        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let active_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        self.desired_backdrop_style =
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover());
        let is_headless = runtime.is_headless;
        let dark = runtime.effective_dark_theme();
        let calc_for_ui = calc.clone();
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            if !is_headless {
                state.dark = dark;
            }
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.set_glass_effect_style(active_glass);
            state.reset_for_open();
            state.set_results(ui_items, calc_for_ui);
        });
        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc, runtime);
        }

        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_relocate_async_state(
        &mut self,
        target: DisplayDescriptor,
        runtime: &Arc<ShellRuntime>,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        let locale = runtime.locale();
        let active_cfg = runtime.current_motion_config();
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let active_glass = crate::state::win32_to_ui_glass_style(runtime.glass_effect_style());
        let shadow_margin = self.shadow_margin_dip();
        self.reduce_transparency = runtime.effective_backdrop_disabled();
        self.desired_backdrop_style =
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover());
        let is_headless = runtime.is_headless;
        let dark = runtime.effective_dark_theme();
        runtime.spotlight_handle.update(move |state, _| {
            state.set_locale(locale);
            if !is_headless {
                state.dark = dark;
            }
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.set_glass_effect_style(active_glass);
            state.is_open = true;
            state.query.focused = true;
        });

        let height_dip = self.last_height_dip.max(SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0);
        self.prepare_show_or_pending(target, height_dip)
    }

    fn prepare_show_or_pending(
        &mut self,
        target: DisplayDescriptor,
        height_dip: f32,
    ) -> (Option<SpotlightPresentPlan>, Option<(i32, i32)>) {
        if self.hwnd == 0 {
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
            self.pending_open_height_dip = Some(height_dip);
            self.set_open_state(true);
            let outer_pos = if self.release_on_close {
                (placement.outer_rect_px.left, placement.outer_rect_px.top)
            } else {
                (placement.card_rect_px.left, placement.card_rect_px.top)
            };
            return (None, Some(outer_pos));
        }

        let plan =
            self.prepare_present_plan(target, height_dip, "show_spotlight_window failed");
        (plan, None)
    }

    /// Toggles Spotlight on the live cursor/foreground monitor (closing only on same-monitor
    /// repeat trigger, relocating seamlessly across displays).
    #[allow(dead_code)]
    pub fn toggle_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let target = resolve_runtime_target_monitor(None, runtime);
        match decide_spotlight_trigger_action(self.is_open, self.active_monitor, target.hmonitor) {
            SpotlightTriggerAction::Close => {
                self.close_with_state(state, runtime);
            }
            SpotlightTriggerAction::OpenOn(_) => {
                if self.hwnd == 0 && !self.release_on_close {
                    return;
                }
                runtime.close_apps_launcher();
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) = self.prepare_open_with_state(target, state, runtime);
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                self.commit_show_inline(plan_opt, pending_pos, runtime);
            }
            SpotlightTriggerAction::RelocateTo(_) => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
                let (plan_opt, pending_pos) =
                    self.prepare_relocate_with_state(target, state, runtime);
                if target.hmonitor != 0 {
                    runtime.set_active_focus_monitor(target.hmonitor);
                }
                self.commit_show_inline(plan_opt, pending_pos, runtime);
            }
        }
    }

    /// Opens Spotlight synchronously on the owning Rune UI thread when `SpotlightState` is
    /// already borrowed inside `spotlight_handle.update(...)`.
    #[allow(dead_code)]
    pub fn open_with_state(
        &mut self,
        state: &mut shell_ui::SpotlightState,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        runtime.close_apps_launcher();
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let target = resolve_runtime_target_monitor(None, runtime);
        let (plan_opt, pending_pos) = self.prepare_open_with_state(target, state, runtime);
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        self.commit_show_inline(plan_opt, pending_pos, runtime);
    }

    /// Opens Spotlight on the live cursor/foreground monitor, resets query, populates initial
    /// results, acquires keyboard focus, and enables `FocusDismissSubclass`.
    #[allow(dead_code)]
    pub fn open(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
        _self_arc: &Arc<Mutex<Self>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        runtime.close_apps_launcher();
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }
        let target = resolve_runtime_target_monitor(None, runtime);
        let (plan_opt, pending_pos) = self.prepare_open_async_state(target, runtime);
        if target.hmonitor != 0 {
            runtime.set_active_focus_monitor(target.hmonitor);
        }
        self.commit_show_inline(plan_opt, pending_pos, runtime);
    }

    #[allow(dead_code)]
    fn commit_show_inline(
        &mut self,
        plan_opt: Option<SpotlightPresentPlan>,
        pending_pos: Option<(i32, i32)>,
        runtime: &ShellRuntime,
    ) {
        if let Some(pos) = pending_pos {
            runtime.spotlight_handle.set_position(pos);
            runtime.spotlight_handle.open();
        } else if let Some(plan) = plan_opt {
            runtime.spotlight_handle.open();
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, true);
        }
    }

    #[allow(dead_code)]
    pub(super) fn show_on_descriptor(&mut self, target: DisplayDescriptor, height_dip: f32) {
        let Some(plan) =
            self.prepare_present_plan(target, height_dip, "show_spotlight_window failed")
        else {
            return;
        };
        let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
        self.finish_present_plan(plan_hwnd, backdrop, ok, true);
    }

    /// Synchronous lock-free query update used inline inside `SpotlightCallbacks::on_query_change_sync`:
    /// updates controller entries & resizes the open window, returning `(items, calc)` directly to
    /// `SpotlightState` so typing + immediate `Enter` activates the fresh query result immediately.
    pub fn handle_query_change_sync_arc(
        spotlight: &Arc<Mutex<Self>>,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> (Vec<shell_ui::SpotlightResultItem>, Option<String>) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        let (ui_items, calc, plan_opt) = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return (Vec::new(), None);
            };
            ctrl.prepare_query_change_inner(query, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
        (ui_items, calc)
    }

    /// Lock-free query update: resizes an open Spotlight window in-place on its active monitor
    /// strictly outside `Mutex<SpotlightController>`.
    #[allow(dead_code)]
    pub fn handle_query_change_arc(
        spotlight: &Arc<Mutex<Self>>,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        let plan_opt = {
            let Ok(mut ctrl) = spotlight.lock() else {
                return;
            };
            ctrl.prepare_query_change(query, runtime)
        };
        if let Some(plan) = plan_opt {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            if let Ok(mut ctrl) = spotlight.lock() {
                ctrl.finish_present_plan(plan_hwnd, backdrop, ok, false);
            }
        }
    }

    fn prepare_query_change_inner(
        &mut self,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> (
        Vec<shell_ui::SpotlightResultItem>,
        Option<String>,
        Option<SpotlightPresentPlan>,
    ) {
        self.last_query = query.to_string();
        let (entries, calc) = compute_ranked_entries(query, runtime);
        let new_height_dip = exact_spotlight_height_dip(calc.is_some(), entries.len());
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let (ui_items, misses) = runtime.icon_store.build_spotlight_items_cached_only(&entries);
        self.last_calc = calc.clone();
        self.current_entries = entries.clone();

        if !misses.is_empty() {
            self.spawn_miss_icon_loader(expected_gen, entries, misses, calc.clone(), runtime);
        }

        let mut plan_opt = None;
        if self.is_open && (new_height_dip - self.last_height_dip).abs() > 0.5 {
            let target = self.resolved_active_descriptor(runtime);
            if self.hwnd != 0 {
                plan_opt = self.prepare_present_plan(
                    target,
                    new_height_dip,
                    "Spotlight resize show_spotlight_window failed",
                );
            } else {
                let placement = compute_spotlight_placement_for_monitor(
                    (SPOTLIGHT_WIDTH_DIP, new_height_dip),
                    self.shadow_margin_dip(),
                    target,
                );
                self.last_height_dip = new_height_dip;
                self.last_placement = Some(placement);
                if self.pending_open_height_dip.is_some() {
                    self.pending_open_height_dip = Some(new_height_dip);
                }
            }
        }
        (ui_items, calc, plan_opt)
    }

    #[allow(dead_code)]
    fn prepare_query_change(
        &mut self,
        query: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightPresentPlan> {
        let (ui_items, calc, plan_opt) = self.prepare_query_change_inner(query, runtime);
        runtime.spotlight_handle.update(move |state, _| {
            state.set_results(ui_items, calc);
        });
        plan_opt
    }

    /// Updates ranked results, live calculator, icons, and dynamic window height on every keystroke.
    #[allow(dead_code)]
    pub fn handle_query_change(&mut self, query: &str, runtime: &Arc<ShellRuntime>) {
        let _stage = enter_ui_stage(UiStage::SpotlightQuery);
        if let Some(plan) = self.prepare_query_change(query, runtime) {
            let (plan_hwnd, backdrop, ok) = execute_present_plan(plan);
            self.finish_present_plan(plan_hwnd, backdrop, ok, false);
        }
    }

    /// Resolves a Spotlight result `id` from `current_entries`, falling back to live Dock windows,
    /// built-in commands, indexed shortcuts/UWP catalog, or direct `uwp:<AUMID>` synthesis.
    pub fn resolve_entry_by_id(&self, id: &str, runtime: &ShellRuntime) -> Option<SpotlightEntry> {
        if let Some(found) = self.current_entries.iter().find(|e| e.id == id).cloned() {
            return Some(found);
        }
        if let Some(raw_hex) = id.strip_prefix("win:") {
            let trimmed = raw_hex.trim();
            let hex = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if let Ok(hwnd) = isize::from_str_radix(hex, 16) {
                let dock_apps = runtime
                    .dock_entries
                    .read()
                    .unwrap_or_else(|e| e.into_inner());
                for app in dock_apps.iter() {
                    let has_hwnd = app.hwnds.contains(&hwnd)
                        || app.windows.iter().any(|w| w.hwnd == hwnd);
                    if has_hwnd {
                        let win_title = app
                            .windows
                            .iter()
                            .find(|w| w.hwnd == hwnd)
                            .map(|w| w.title.clone())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| app.title.clone());
                        return Some(SpotlightEntry {
                            id: id.to_string(),
                            title: win_title,
                            subtitle: app.title.clone(),
                            kind: SpotlightItemKind::OpenWindow,
                            category: AppCategory::Utilities,
                            launch_path: app.launch_path.clone().or_else(|| app.exe_path.clone()),
                            hwnd: Some(hwnd),
                            command_id: None,
                            icon_path: app.exe_path.clone(),
                            aumid: None,
                        });
                    }
                }
            }
        }
        if id.starts_with("cmd:")
            && let Some(cmd) = builtin_commands_for_locale(runtime.system_locale())
                .into_iter()
                .find(|c| c.id == id)
        {
            return Some(cmd);
        }
        if let Some(ref idx) = runtime.spotlight_indexer {
            let apps_snap = idx.list_apps_snapshot();
            if let Some(found) = apps_snap.iter().find(|e| e.id == id).cloned() {
                return Some(found);
            }
            let merged = runtime.merged_launcher_catalog(apps_snap);
            if let Some(found) = merged.into_iter().find(|e| e.id == id) {
                return Some(found);
            }
        } else {
            let merged = runtime.merged_launcher_catalog(Vec::new());
            if let Some(found) = merged.into_iter().find(|e| e.id == id) {
                return Some(found);
            }
        }
        if let Some(aumid) = id
            .strip_prefix("uwp:")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(SpotlightEntry {
                id: id.to_string(),
                title: aumid.to_string(),
                subtitle: String::new(),
                kind: SpotlightItemKind::Application,
                category: AppCategory::Utilities,
                launch_path: Some(PathBuf::from(format!(r"shell:AppsFolder\{aumid}"))),
                hwnd: None,
                command_id: None,
                icon_path: None,
                aumid: Some(aumid.to_string()),
            });
        }
        None
    }

    /// Activates the selected Spotlight result by `id`, closes Spotlight, and returns the entry.
    #[allow(dead_code)]
    pub fn handle_activate_result(
        &mut self,
        id: &str,
        runtime: &Arc<ShellRuntime>,
    ) -> Option<SpotlightEntry> {
        let entry = self.resolve_entry_by_id(id, runtime);
        self.close(runtime);
        entry
    }
}
