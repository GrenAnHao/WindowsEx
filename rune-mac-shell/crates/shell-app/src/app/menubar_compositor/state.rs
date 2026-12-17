use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

use rune::WindowHandle;
use shell_compositor::{
    BackdropRegion, BackdropStyle, HostBackdropController, InteractiveHitRegions,
    MenuSurfaceSubclass, PendingDpiSlot, ensure_menubar_overlay_topmost_interactive,
    get_hwnd_dpi_scale, set_menubar_fullscreen_hidden,
};
use shell_ui::MenuBarBackdropMode;
use shell_win32::MonitorMetrics;

use crate::layout::{
    MAX_GPU_SURFACE_DIM_PX, ShellWindowLayout, compute_shell_layout,
    menubar_interactive_client_rect_px,
};
use crate::popovers::PopoverMonitorContext;
use crate::state::ShellRuntime;

use super::hit_test::sync_menubar_title_capture_regions_for_monitor;

/// Global slot cleared on exit so `App::on_window_geometry` (plain `fn` pointer) can forward
/// MenuBar resize/DPI events to `MenuBarCompositorState`.
pub(crate) static MENUBAR_COMPOSITOR_SLOT: OnceLock<Mutex<Option<Arc<Mutex<MenuBarCompositorState>>>>> =
    OnceLock::new();

/// Live Win32 compositor attachment for one `MenuBar` window (primary or secondary monitor,
/// fixed `28 DIP` height).
pub(crate) struct MenuBarCompositorState {
    pub(crate) monitor_id: isize,
    pub(crate) is_primary: bool,
    pub(crate) layout_slot: Arc<RwLock<ShellWindowLayout>>,
    pub(crate) pending_reconfigure: Arc<Mutex<Option<ShellWindowLayout>>>,
    pub(crate) window_handle: Option<WindowHandle>,
    pub(crate) hwnd: isize,
    pub(crate) dpi_scale: f32,
    pub(crate) size_dip: (f32, f32),
    pub(crate) backdrop_mode: MenuBarBackdropMode,
    pub(crate) reduce_transparency: bool,
    pub(crate) backdrop_disabled: bool,
    pub(crate) fullscreen_hidden: bool,
    pub(crate) backdrop_visible_applied: bool,
    pub(crate) runtime: Option<Weak<ShellRuntime>>,
    pub(crate) applied_backdrop_style: Option<BackdropStyle>,
    pub(crate) capture_regions: InteractiveHitRegions,
    pub(crate) surface_subclass: Option<MenuSurfaceSubclass>,
    pub(crate) pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    pub(crate) backdrop: Option<HostBackdropController>,
}

impl MenuBarCompositorState {
    pub(crate) fn new() -> Self {
        Self::new_for_monitor(0, true, compute_shell_layout((0, 0), (1920, 1080), 1.0))
    }

    pub(crate) fn new_for_monitor(monitor_id: isize, is_primary: bool, layout: ShellWindowLayout) -> Self {
        Self {
            monitor_id,
            is_primary,
            layout_slot: Arc::new(RwLock::new(layout)),
            pending_reconfigure: Arc::new(Mutex::new(None)),
            window_handle: None,
            hwnd: 0,
            dpi_scale: layout.scale.max(0.5) as f32,
            size_dip: layout.menubar_size_dip,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            reduce_transparency: false,
            backdrop_disabled: false,
            fullscreen_hidden: false,
            backdrop_visible_applied: false,
            runtime: None,
            applied_backdrop_style: None,
            capture_regions: InteractiveHitRegions::new(),
            surface_subclass: None,
            pending_dpi_slot: None,
            backdrop: None,
        }
    }

    pub(crate) fn with_initial_appearance(
        mut self,
        backdrop_mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) -> Self {
        self.backdrop_mode = backdrop_mode;
        self.reduce_transparency = reduce_transparency;
        self
    }

    pub(crate) fn desired_backdrop_region(&self) -> Option<(BackdropRegion, f32)> {
        if self.fullscreen_hidden
            || self.reduce_transparency
            || self.backdrop_disabled
            || self.backdrop_mode == MenuBarBackdropMode::TahoeTransparent
        {
            return None;
        }
        if self.size_dip.0 > 0.0 && self.size_dip.1 > 0.0 {
            Some((
                BackdropRegion::new(0.0, 0.0, self.size_dip.0, self.size_dip.1, 0.0),
                self.dpi_scale.max(0.5),
            ))
        } else {
            None
        }
    }

    pub(crate) fn reconcile_backdrop_visibility(&mut self, force_update: bool) {
        let desired = self.desired_backdrop_region();
        if let Some(backdrop) = self.backdrop.as_mut() {
            match desired {
                Some((region, scale)) => {
                    if force_update || !self.backdrop_visible_applied {
                        match backdrop.update_region(region, scale) {
                            Ok(()) => self.backdrop_visible_applied = true,
                            Err(err) => eprintln!(
                                "[shell-app] MenuBar HostBackdrop update_region failed: {err}"
                            ),
                        }
                    }
                }
                None => {
                    if force_update || self.backdrop_visible_applied {
                        let _ = backdrop.hide();
                        self.backdrop_visible_applied = false;
                    }
                }
            }
        } else {
            self.backdrop_visible_applied = false;
        }
    }

    pub(crate) fn current_monitor_context(&self, runtime: &ShellRuntime) -> PopoverMonitorContext {
        let lay = *self.layout_slot.read().unwrap_or_else(|e| e.into_inner());
        let metrics = MonitorMetrics::from_raw(
            lay.monitor_origin.0,
            lay.monitor_origin.1,
            lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
            lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            (lay.scale * 96.0).round().max(48.0) as u32,
        );
        let eff_id = if self.is_primary {
            let pid = runtime.primary_monitor_id();
            if pid != 0 { pid } else { self.monitor_id }
        } else {
            self.monitor_id
        };
        PopoverMonitorContext::for_menubar(eff_id, metrics, lay, self.hwnd)
    }

    /// Synchronizes the DirectComposition `HostBackdrop` visual strictly after Rune presents a
    /// frame with `(mode, reduce_transparency)`, preventing dual-slot DWM desynchronization and
    /// ensuring secondary MenuBars never get stuck with a hidden `HostBackdrop` in `FrostedBar`.
    pub(crate) fn sync_presented_backdrop_mode(
        &mut self,
        mode: MenuBarBackdropMode,
        reduce_transparency: bool,
    ) {
        let (backdrop_disabled, desired_style) = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or_else(
                || {
                    (
                        reduce_transparency,
                        (!reduce_transparency).then(BackdropStyle::dock_and_menubar),
                    )
                },
                |rt| {
                    (
                        rt.effective_backdrop_disabled(),
                        rt.resolved_backdrop_style(BackdropStyle::dock_and_menubar()),
                    )
                },
            );
        let style_changed = desired_style.is_some_and(|s| self.applied_backdrop_style != Some(s));
        let mode_changed = self.backdrop_mode != mode
            || self.reduce_transparency != reduce_transparency
            || self.backdrop_disabled != backdrop_disabled
            || style_changed;
        self.backdrop_mode = mode;
        self.reduce_transparency = reduce_transparency;
        self.backdrop_disabled = backdrop_disabled;
        if self.fullscreen_hidden {
            return;
        }
        let want_backdrop =
            !backdrop_disabled && mode != MenuBarBackdropMode::TahoeTransparent;
        if want_backdrop
            && let (Some(bd), Some(style)) = (self.backdrop.as_mut(), desired_style)
            && self.applied_backdrop_style != Some(style)
            && bd.set_style(style).is_ok()
        {
            self.applied_backdrop_style = Some(style);
        }
        if !mode_changed && self.backdrop_visible_applied == want_backdrop {
            return;
        }
        self.reconcile_backdrop_visibility(mode_changed);
    }

    pub(crate) fn begin_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if self.hwnd == 0 {
            return;
        }
        if let Some(backdrop) = self.backdrop.as_mut() {
            let _ = backdrop.hide();
        }
    }

    pub(crate) fn finish_fullscreen_hide(&mut self) {
        self.fullscreen_hidden = true;
        self.backdrop_visible_applied = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(true);
        }
        if self.hwnd == 0 {
            return;
        }
        if let Err(err) =
            set_menubar_fullscreen_hidden(self.hwnd, true, self.backdrop.as_mut(), None)
        {
            eprintln!("[shell-app] MenuBar finish_fullscreen_hide failed: {err}");
        }
    }

    pub(crate) fn begin_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        if let Some(ref sub) = self.surface_subclass {
            sub.set_paint_suppressed(false);
        }
        if self.hwnd == 0 {
            return;
        }
        let restore_region = self.desired_backdrop_region();
        match set_menubar_fullscreen_hidden(
            self.hwnd,
            false,
            self.backdrop.as_mut(),
            restore_region,
        ) {
            Ok(()) => {
                self.backdrop_visible_applied = restore_region.is_some() && self.backdrop.is_some();
            }
            Err(err) => {
                eprintln!("[shell-app] MenuBar begin_fullscreen_show failed: {err}");
            }
        }
    }

    pub(crate) fn finish_fullscreen_show(&mut self) {
        self.fullscreen_hidden = false;
        self.apply_geometry(self.size_dip.0, self.size_dip.1, self.dpi_scale);
        if self.hwnd != 0 {
            let _ = ensure_menubar_overlay_topmost_interactive(self.hwnd);
        }
    }

    pub(crate) fn sync_primary_monitor_id_and_capture_regions(&mut self, primary_hmon: isize) {
        if !self.is_primary || primary_hmon == 0 {
            return;
        }
        self.monitor_id = primary_hmon;
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            self.monitor_id,
            self.is_primary,
            self.dpi_scale,
        );
    }

    pub(crate) fn apply_geometry(&mut self, width_dip: f32, height_dip: f32, scale: f32) {
        self.size_dip = (width_dip, height_dip);
        self.dpi_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else if self.hwnd != 0 {
            get_hwnd_dpi_scale(self.hwnd)
        } else {
            1.0
        };
        if self.is_primary
            && let Some(pid) = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .map(|rt| rt.primary_monitor_id())
                .filter(|&id| id != 0)
        {
            self.monitor_id = pid;
        }
        sync_menubar_title_capture_regions_for_monitor(
            &self.capture_regions,
            self.monitor_id,
            self.is_primary,
            self.dpi_scale,
        );
        // Always lock `MenuSurfaceSubclass` interactive hit rect to pure local client coordinates
        // `(0, 0, client_w, client_h)` — NEVER carrying negative X or positive Y monitor origin!
        if width_dip > 0.0 && height_dip > 0.0 {
            let client_w_px = (width_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            let client_h_px = (height_dip * self.dpi_scale)
                .round()
                .clamp(1.0, MAX_GPU_SURFACE_DIM_PX as f32) as u32;
            if let Some(ref sub) = self.surface_subclass {
                sub.set_interactive_client_rect(Some(menubar_interactive_client_rect_px((
                    client_w_px,
                    client_h_px,
                ))));
            }
        }
        if self.fullscreen_hidden {
            return;
        }
        self.reconcile_backdrop_visibility(true);
    }

    /// Enqueues an unlocked atomic MenuBar reposition/DPI resync to execute on the next top-level
    /// `WM_APP_STATE_UPDATED` pump tick (NEVER invokes `SetWindowPos` while locked!).
    pub(crate) fn enqueue_reconfigure_layout(&mut self, layout: ShellWindowLayout) {
        *self.layout_slot.write().unwrap_or_else(|e| e.into_inner()) = layout;
        if self.hwnd == 0 {
            return;
        }
        *self
            .pending_reconfigure
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(layout);
        let _ = self.post_state_updated();
    }

    #[inline]
    pub(crate) fn has_pending_reconfigure(&self) -> bool {
        self.pending_reconfigure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(crate) fn post_state_updated(&self) -> bool {
        self.surface_subclass
            .as_ref()
            .is_some_and(MenuSurfaceSubclass::post_state_updated)
    }

    pub(crate) fn begin_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            let _ = sub.begin_drag_capture();
        }
    }

    pub(crate) fn end_drag_capture(&self) {
        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.end_drag_capture();
        }
    }

    pub(crate) fn detach_hwnd(&mut self, runtime: &ShellRuntime) {
        let old_hwnd = self.hwnd;
        self.pending_dpi_slot = None;
        self.surface_subclass = None;
        self.backdrop = None;
        self.window_handle = None;
        self.hwnd = 0;
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }
}
