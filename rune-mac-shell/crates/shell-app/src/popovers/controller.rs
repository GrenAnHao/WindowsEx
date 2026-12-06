//! Popover monitor anchoring, active source tracking, dismiss-guard targeting, and
//! `PopoverController` window/backdrop lifecycle.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, HostBackdropController, MenuSurfaceEvent, MenuSurfaceSubclass, MonitorBoundsPx,
    OutsideClickDismissGuard, OutsideClickDismissOptions, PopoverAnchor, PopoverDismissTarget,
    RectPx, compute_popover_rect_px, configure_popover_window,
    expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale, get_primary_monitor_bounds_px,
    hide_overlay_window, is_alt_key_down, local_dip_rect_to_screen_px,
    show_popover_window_with_margin, show_popover_window_with_regions,
    sync_window_click_through_ex_style, sync_window_dpi_scale,
};
use shell_ui::{
    DOCK_BOTTOM_MARGIN_DIP, MENUBAR_HEIGHT_DIP, MenuBarTriggerKind, MenuItemHit, MenuSubmenuSide,
    NetworkMenuState, POPOVER_SHADOW_MARGIN_DIP, POPOVER_SUBMENU_GAP_DIP, PopoverContent, UiLocale,
    compute_max_submenu_width_dip, compute_menu_submenu_layout_dip, compute_popover_size_dip,
    hit_test_menu_item_at, hit_test_menu_with_submenu_at,
    menubar::{menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor},
    popover_corner_radius_dip,
};
use shell_win32::{
    DragTarget, MenuSessionEvent, MenuSessionState, MonitorMetrics, PopoverToggleDecision,
    decide_toggle_transition, is_debug_log_enabled, log_info, query_system_min_animate,
    query_system_reduce_motion,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, IsWindow, SetForegroundWindow, SetWindowLongW, WS_EX_NOACTIVATE,
};

use crate::layout::ShellWindowLayout;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

use super::control_center::{
    build_about_pc_state, build_control_center_state, build_network_menu_state,
    finish_volume_slider_drag, volume_scalar_from_slider_rect_x_dip,
};
use super::menu::{
    build_apple_popover_content, build_apps_launcher_menu_content, build_dock_app_menu_content,
    build_dock_settings_menu_content, build_downloads_stack_content,
    build_downloads_stack_menu_content, build_recycle_bin_menu_content,
    build_window_popover_content, build_workspace_popover_content,
};
use super::notification_center::build_notification_center_state;
use super::volume_hud::VolumeHudController;
use super::window_fan::{build_window_fan_content, spawn_window_fan_thumbnail_worker};

/// Monitor-specific anchoring context carried when any Dock-anchored or MenuBar-anchored popover
/// opens on a specific display, ensuring mixed-DPI coordinate and backdrop accuracy.
#[derive(Debug, Clone, Copy)]
pub struct PopoverMonitorContext {
    pub monitor_id: isize,
    pub monitor: MonitorMetrics,
    pub dock_layout: ShellWindowLayout,
    pub trigger_dock_hwnd: isize,
    pub trigger_owner_hwnd: isize,
    pub dock_top_y_dip: f32,
}

impl PopoverMonitorContext {
    /// Builds the monitor anchoring context for the primary display.
    pub fn primary(runtime: &ShellRuntime) -> Self {
        let layout = runtime.current_layout();
        let monitor = MonitorMetrics {
            origin_phys: layout.monitor_origin,
            size_phys: (layout.monitor_size_px.0 as i32, layout.monitor_size_px.1 as i32),
            work_rect_px: (
                layout.monitor_origin.0,
                layout.monitor_origin.1,
                layout.monitor_origin.0 + layout.monitor_size_px.0 as i32,
                layout.monitor_origin.1 + layout.monitor_size_px.1 as i32,
            ),
            dpi: (layout.scale * 96.0).round() as u32,
            scale: layout.scale as f32,
            size_dip: (layout.monitor_width_dip(), layout.monitor_height_dip()),
        };
        Self {
            monitor_id: runtime.primary_monitor_id(),
            monitor,
            dock_layout: layout,
            trigger_dock_hwnd: runtime.dock_hwnd(),
            trigger_owner_hwnd: runtime.menubar_hwnd(),
            dock_top_y_dip: layout.dock_top_y_dip(),
        }
    }

    /// Builds the monitor anchoring context for the monitor currently hosting the singleton Dock.
    pub fn active_dock(runtime: &ShellRuntime) -> Self {
        let layout = runtime.current_dock_layout();
        let monitor = MonitorMetrics {
            origin_phys: layout.monitor_origin,
            size_phys: (layout.monitor_size_px.0 as i32, layout.monitor_size_px.1 as i32),
            work_rect_px: (
                layout.monitor_origin.0,
                layout.monitor_origin.1,
                layout.monitor_origin.0 + layout.monitor_size_px.0 as i32,
                layout.monitor_origin.1 + layout.monitor_size_px.1 as i32,
            ),
            dpi: (layout.scale * 96.0).round() as u32,
            scale: layout.scale as f32,
            size_dip: (layout.monitor_width_dip(), layout.monitor_height_dip()),
        };
        let dock_hwnd = runtime.dock_hwnd();
        Self {
            monitor_id: runtime.active_dock_monitor(),
            monitor,
            dock_layout: layout,
            trigger_dock_hwnd: dock_hwnd,
            trigger_owner_hwnd: dock_hwnd,
            dock_top_y_dip: runtime.current_dock_top_y_dip(),
        }
    }

    /// Builds an explicit monitor anchoring context for a specific `MenuBar` display.
    #[allow(dead_code)]
    pub fn for_menubar(
        monitor_id: isize,
        monitor: MonitorMetrics,
        layout: ShellWindowLayout,
        menubar_hwnd: isize,
    ) -> Self {
        Self {
            monitor_id,
            monitor,
            dock_layout: layout,
            trigger_dock_hwnd: 0,
            trigger_owner_hwnd: menubar_hwnd,
            dock_top_y_dip: layout.dock_top_y_dip(),
        }
    }

    /// Builds an explicit monitor anchoring context for a Dock surface (`dock_layout`, `trigger_dock_hwnd`).
    #[allow(dead_code)]
    pub fn for_monitor(
        monitor: MonitorMetrics,
        dock_layout: ShellWindowLayout,
        trigger_dock_hwnd: isize,
    ) -> Self {
        Self {
            monitor_id: 0,
            monitor,
            dock_layout,
            trigger_dock_hwnd,
            trigger_owner_hwnd: trigger_dock_hwnd,
            dock_top_y_dip: dock_layout.dock_top_y_dip(),
        }
    }

    /// Overrides the live Dock top Y edge in monitor DIPs (reflecting live shrunk pill height).
    #[allow(dead_code)]
    #[inline]
    pub fn with_dock_top_y_dip(mut self, dock_top_y_dip: f32) -> Self {
        self.dock_top_y_dip = dock_top_y_dip;
        self
    }

    #[inline]
    pub fn monitor_bounds_px(&self) -> MonitorBoundsPx {
        MonitorBoundsPx::new(
            self.monitor.origin_phys.0,
            self.monitor.origin_phys.1,
            self.monitor.origin_phys.0 + self.monitor.size_phys.0,
            self.monitor.origin_phys.1 + self.monitor.size_phys.1,
        )
    }

    #[inline]
    pub fn dpi_scale(&self) -> f32 {
        self.monitor.scale.max(0.5)
    }
}

/// Computes `(card_rect_px, outer_window_rect_px, inner_card_client_rect_px)` for a popover
/// anchored on `monitor` at `monitor.scale`, supporting arbitrary multi-monitor negative/offset
/// origins and mixed DPI (e.g., 150% primary + 100% secondary).
#[allow(dead_code)]
pub fn compute_dock_popover_rects_px(
    anchor: PopoverAnchor,
    size_dip: (f32, f32),
    monitor: MonitorMetrics,
    shadow_margin_dip: f32,
) -> (RectPx, RectPx, RectPx) {
    let scale = monitor.scale.max(0.5);
    let bounds = MonitorBoundsPx::new(
        monitor.origin_phys.0,
        monitor.origin_phys.1,
        monitor.origin_phys.0 + monitor.size_phys.0,
        monitor.origin_phys.1 + monitor.size_phys.1,
    );
    let card_rect_px = compute_popover_rect_px(anchor, size_dip, bounds, scale);
    let (outer_rect_px, inner_client_px) =
        expand_card_rect_with_shadow_margin_px(card_rect_px, shadow_margin_dip, scale);
    (card_rect_px, outer_rect_px, inner_client_px)
}

/// Identifies what triggered the currently visible `PopoverWindow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivePopoverSource {
    MenuBar(MenuBarTriggerKind),
    DockApp(String),
    DockWindowFan(String),
    DockAppsLauncherMenu,
    DockDownloadsStack,
    DockDownloadsStackMenu,
    DockRecycleBin,
    DockSettings,
    AboutPc,
    TrayTooltip(String),
}

impl ActivePopoverSource {
    #[inline]
    pub fn is_dock_popover(&self) -> bool {
        matches!(
            self,
            Self::DockApp(_)
                | Self::DockWindowFan(_)
                | Self::DockAppsLauncherMenu
                | Self::DockDownloadsStack
                | Self::DockDownloadsStackMenu
                | Self::DockRecycleBin
                | Self::DockSettings
        )
    }

    #[inline]
    pub fn is_window_fan(&self) -> bool {
        matches!(self, Self::DockWindowFan(_))
    }

    #[inline]
    pub fn is_tooltip(&self) -> bool {
        matches!(self, Self::TrayTooltip(_))
    }

    #[inline]
    pub fn menubar_trigger_kind(&self) -> Option<MenuBarTriggerKind> {
        match self {
            Self::MenuBar(kind) => Some(*kind),
            Self::AboutPc => Some(MenuBarTriggerKind::AppleMenu),
            Self::DockApp(_)
            | Self::DockWindowFan(_)
            | Self::DockAppsLauncherMenu
            | Self::DockDownloadsStack
            | Self::DockDownloadsStackMenu
            | Self::DockRecycleBin
            | Self::DockSettings
            | Self::TrayTooltip(_) => None,
        }
    }
}

/// Delay before releasing `PopoverWindow`'s DX12 SwapChain after hiding a tray hover tooltip so
/// gliding horizontally across adjacent tray icons reuses the live surface without GPU thrash.
const TOOLTIP_RELEASE_DEBOUNCE_MS: u64 = 1200;

/// Synthetic [`ActivePopoverSource::TrayTooltip`] identifier reserved for the MenuBar external
/// network icon's hover focus-tooltip bubble so hiding it never disturbs third-party tray tooltips.
pub(super) const MENUBAR_NETWORK_TOOLTIP_ID: &str = "__menubar_network__";

/// Builds a live [`PopoverDismissTarget`] referencing `popover_hwnd` (`GetWindowRect`) and the
/// active trigger button's physical screen rect(s) derived from `GetWindowRect(trigger_owner_hwnd)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_popover_dismiss_target(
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

    if let Some(kind) = source.menubar_trigger_kind() {
        let anchor_x_dip = match anchor {
            PopoverAnchor::BelowMenuBar { anchor_x_dip, .. } => anchor_x_dip,
            PopoverAnchor::TopRight { .. } | PopoverAnchor::AboveDock { .. } => {
                let bar_w = layout.menubar_size_dip.0;
                match kind {
                    MenuBarTriggerKind::Clock => (bar_w - 64.0).max(0.0),
                    MenuBarTriggerKind::ControlCenter => (bar_w - 150.0).max(0.0),
                    MenuBarTriggerKind::Network => (bar_w - 180.0).max(0.0),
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
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
            layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
        );
        let fallback_trigger_rects_px = trigger_local_rects_dip
            .iter()
            .map(|&r| local_dip_rect_to_screen_px(fallback_owner, r, scale))
            .collect();

        PopoverDismissTarget {
            popover_hwnd,
            fallback_popover_rect_px,
            extra_popover_rects_px: Vec::new(),
            trigger_owner_hwnd,
            trigger_local_rects_dip,
            fallback_trigger_rects_px,
        }
    } else {
        // Dock context menu: protect the clicked Dock icon (including upward fisheye headroom) so
        // right-clicking the same icon toggles off cleanly and left-clicking it activates the app
        // without an outside-click dismiss race. Convert monitor-relative `anchor_x_dip` back into
        // Dock-window-local DIPs by subtracting `layout.dock_offset_x_dip()`.
        let dock_offset_x = layout.dock_offset_x_dip();
        let dock_win_h = layout.dock_size_dip.1.max(1.0);
        let metrics = layout.dock_scale_metrics();
        let trigger_local_rects_dip = match anchor {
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
            layout.dock_pos_px.0,
            layout.dock_pos_px.1,
            layout.dock_pos_px.0 + layout.dock_size_px.0 as i32,
            layout.dock_pos_px.1 + layout.dock_size_px.1 as i32,
        );
        let fallback_trigger_rects_px = trigger_local_rects_dip
            .iter()
            .map(|&r| local_dip_rect_to_screen_px(fallback_owner, r, scale))
            .collect();

        PopoverDismissTarget {
            popover_hwnd,
            fallback_popover_rect_px,
            extra_popover_rects_px: Vec::new(),
            trigger_owner_hwnd,
            trigger_local_rects_dip,
            fallback_trigger_rects_px,
        }
    }
}


struct PendingPopoverShow {
    source: ActivePopoverSource,
    anchor: PopoverAnchor,
    monitor_ctx: Option<PopoverMonitorContext>,
    size_dip: (f32, f32),
    corner_radius_dip: f32,
    needs_dismiss_guard: bool,
    dismiss_generation: u64,
}

type SliderRectDipSlot = Arc<Mutex<Option<(f32, f32, f32, f32)>>>;

/// Live Win32 compositor and dismiss-guard controller for the shared `PopoverWindow`.
///
/// In live mode (`release_on_close = true`), `PopoverWindow` uses Rune's
/// `.windowless().release_gpu_when_closed()` so zero SwapChain/Renderer/HostBackdrop memory is
/// held while hidden; opening recreates the HWND lazily and closing releases GPU surfaces immediately.
pub struct PopoverController {
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    surface_subclass: Option<Arc<Mutex<MenuSurfaceSubclass>>>,
    backdrop: Option<HostBackdropController>,
    dismiss_guard: Option<OutsideClickDismissGuard>,
    volume_hud: Option<Weak<Mutex<VolumeHudController>>>,
    slider_rect_win_dip: SliderRectDipSlot,
    pub(super) active_source: Option<ActivePopoverSource>,
    pub(super) active_content: Option<PopoverContent>,
    active_card_rect_px: Option<RectPx>,
    active_open_submenu: Option<usize>,
    active_submenu_side: MenuSubmenuSide,
    active_parent_card_rect_px: Option<RectPx>,
    active_submenu_card_rect_px: Option<RectPx>,
    active_dismiss_target: Option<PopoverDismissTarget>,
    last_anchor: Option<PopoverAnchor>,
    last_monitor_ctx: Option<PopoverMonitorContext>,
    dismiss_generation: u64,
    tooltip_generation: u64,
    consumed_toggle: bool,
    pub(super) last_hover_switch_at: Option<Instant>,
    deferred_release_at: Option<Instant>,
    release_on_close: bool,
    pending_show: Option<PendingPopoverShow>,
    launcher_hotkey_label: String,
}

impl PopoverController {
    pub fn new(launcher_hotkey_label: String, release_on_close: bool) -> Self {
        Self {
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            surface_subclass: None,
            backdrop: None,
            dismiss_guard: None,
            volume_hud: None,
            slider_rect_win_dip: Arc::new(Mutex::new(None)),
            active_source: None,
            active_content: None,
            active_card_rect_px: None,
            active_open_submenu: None,
            active_submenu_side: MenuSubmenuSide::Right,
            active_parent_card_rect_px: None,
            active_submenu_card_rect_px: None,
            active_dismiss_target: None,
            last_anchor: None,
            last_monitor_ctx: None,
            dismiss_generation: 0,
            tooltip_generation: 0,
            consumed_toggle: false,
            last_hover_switch_at: None,
            deferred_release_at: None,
            release_on_close,
            pending_show: None,
            launcher_hotkey_label,
        }
    }

    /// Links the `VolumeHudController` so opening Control Center immediately hides any visible
    /// Volume HUD without leaving an empty glass box.
    pub fn set_volume_hud(&mut self, volume_hud: Weak<Mutex<VolumeHudController>>) {
        self.volume_hud = Some(volume_hud);
    }

    /// Synchronizes `OutsideClickDismissGuard` pause state so MenuBar press/drag states pause
    /// outside-click dismissal while settled MenuBar popovers (`StickyOpen`), `AboutPc`, and Dock
    /// context menus allow immediate outside-click & Escape dismissal.
    pub fn sync_dismiss_guard_paused(&self, runtime: &ShellRuntime) {
        if let Some(guard) = self.dismiss_guard.as_ref() {
            guard.set_paused(self.should_pause_dismiss_guard(runtime));
        }
    }

    fn should_pause_dismiss_guard(&self, runtime: &ShellRuntime) -> bool {
        if runtime.menu_session_active_drag().is_some() {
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
                | ActivePopoverSource::TrayTooltip(_),
            )
            | None => false,
        }
    }

    /// Immediately hides any visible Volume HUD when Control Center opens.
    pub fn hide_volume_hud_now(&self) {
        if let Some(hud_weak) = &self.volume_hud
            && let Some(hud_arc) = hud_weak.upgrade()
            && let Ok(mut hud) = hud_arc.lock()
        {
            hud.hide();
        }
    }

    /// Returns the active card's physical screen rectangle (excluding the `20 DIP` shadow margin).
    #[allow(dead_code)]
    pub fn active_card_rect_px(&self) -> Option<RectPx> {
        self.active_card_rect_px
    }

    /// Returns all active popover card physical screen rectangles (parent + any open cascading
    /// submenu card, excluding shadow margins).
    pub fn active_card_rects_px(&self) -> Vec<RectPx> {
        let mut rects = Vec::with_capacity(2);
        if let Some(parent) = self.active_parent_card_rect_px.or(self.active_card_rect_px) {
            rects.push(parent);
        }
        if let Some(submenu) = self.active_submenu_card_rect_px {
            rects.push(submenu);
        }
        rects
    }

    /// Returns the currently displayed [`PopoverContent`], if any.
    #[allow(dead_code)]
    pub fn active_content(&self) -> Option<&PopoverContent> {
        self.active_content.as_ref()
    }

    /// Returns `true` when `(win_x_dip, win_y_dip)` in Popover-window DIPs falls inside the visible
    /// inner card bounds (excluding any transparent `20 DIP` shadow margin and air gap).
    pub fn is_window_point_in_card_dip(&self, win_x_dip: f32, win_y_dip: f32) -> bool {
        let Some(ref content) = self.active_content else {
            return false;
        };
        if !win_x_dip.is_finite() || !win_y_dip.is_finite() {
            return false;
        }
        let m = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let lx = win_x_dip - m;
        let ly = win_y_dip - m;
        let contains_rect = |r: [f32; 4]| {
            lx >= r[0] && lx <= r[0] + r[2] && ly >= r[1] && ly <= r[1] + r[3]
        };
        if let Some(layout) = compute_menu_submenu_layout_dip(
            content,
            self.active_open_submenu,
            self.active_submenu_side,
        ) {
            return contains_rect(layout.parent_rect)
                || layout.submenu_rect.is_some_and(contains_rect)
                || layout.bridge_rect.is_some_and(contains_rect);
        }
        let (cw, ch) = compute_popover_size_dip(content);
        lx >= 0.0 && lx <= cw && ly >= 0.0 && ly <= ch
    }

    /// Hit-tests the currently displayed menu at Popover-window DIP coordinates `(x_dip, y_dip)`,
    /// including any open cascading submenu card.
    pub fn hit_test_active_menu(&self, x_dip: f32, y_dip: f32, alt_held: bool) -> Option<MenuItemHit> {
        let m = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let lx = x_dip - m;
        let ly = y_dip - m;
        self.active_content.as_ref().and_then(|c| match c {
            PopoverContent::Menu { .. } => hit_test_menu_with_submenu_at(
                c,
                self.active_open_submenu,
                self.active_submenu_side,
                lx,
                ly,
                alt_held,
            ),
            _ => hit_test_menu_item_at(c, lx, ly, alt_held),
        })
    }

    /// Clones the Rune `WindowHandle` and raw HWND for UI-thread scale resynchronization.
    pub(crate) fn window_handle_and_hwnd(&self) -> (Option<WindowHandle>, isize) {
        (self.window_handle.clone(), self.hwnd)
    }

    /// Configures a newly created (or lazily recreated) `PopoverWindow` HWND (`WS_EX_NOACTIVATE`),
    /// attaches `BackdropStyle::popover()` `HostBackdropController`, and immediately completes any
    /// queued lazy open request.
    ///
    /// Note: Intentionally does NOT install `FocusDismissSubclass` (`WM_ACTIVATE(WA_INACTIVE)` /
    /// `WM_KILLFOCUS` must NEVER auto-dismiss a non-activating popover).
    #[allow(clippy::too_many_lines)]
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.set_popover_hwnd(hwnd);

        if let Err(err) = configure_popover_window(hwnd) {
            eprintln!("[shell-app] Popover configure_popover_window failed: {err}");
        }
        let click_logger = is_debug_log_enabled().then(|| {
            Arc::new(|msg: u32, x: i32, y: i32| {
                log_info(format!("popover click msg=0x{msg:x} client=({x}, {y})"));
            }) as Arc<dyn Fn(u32, i32, i32) + Send + Sync>
        });
        match MenuSurfaceSubclass::install_with_events(hwnd, false, click_logger, None, None) {
            Ok(sub) => {
                let sub_arc = Arc::new(Mutex::new(sub));
                // Capture `Weak` references inside `event_hook` so `MenuSurfaceSubclass` (`on_event`)
                // never forms a strong `Arc` reference cycle with `sub_arc`, `self_arc`, or `runtime`.
                let sub_for_hook = Arc::downgrade(&sub_arc);
                let rt_weak = Arc::downgrade(runtime);
                let pop_weak = Arc::downgrade(self_arc);
                let slider_cache = Arc::clone(&self.slider_rect_win_dip);
                let event_hook: shell_compositor::MenuSurfaceEventHook = Arc::new(move |ev| {
                    let Some(rt_ev) = rt_weak.upgrade() else {
                        return;
                    };
                    match ev {
                        MenuSurfaceEvent::AltKeyChanged { alt_down } => {
                            rt_ev.set_option_alt_held(alt_down);
                        }
                        MenuSurfaceEvent::SettingChange(ev) => {
                            if ev.affects_window_animations() {
                                rt_ev.sync_os_animation_settings(
                                    query_system_reduce_motion(),
                                    query_system_min_animate(),
                                );
                            }
                            if ev.affects_reduce_transparency() {
                                let _ = rt_ev.refresh_personalize_from_os();
                            }
                        }
                        MenuSurfaceEvent::MouseDown {
                            msg: 0x0201 | 0x0203,
                            client_x,
                            client_y,
                            ..
                        } => {
                            if !rt_ev.is_control_center_open() {
                                return;
                            }
                            let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                            let win_x_dip = client_x as f32 / eff_scale;
                            let win_y_dip = client_y as f32 / eff_scale;
                            let rect_opt = *slider_cache.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some((rx, ry, rw, rh)) = rect_opt
                                && win_x_dip >= rx
                                && win_x_dip <= rx + rw
                                && win_y_dip >= ry
                                && win_y_dip <= ry + rh
                            {
                                let scalar = volume_scalar_from_slider_rect_x_dip(
                                    (rx, ry, rw, rh),
                                    win_x_dip,
                                );
                                let _ = rt_ev.handle_menu_session(MenuSessionEvent::BeginDrag {
                                    target: DragTarget::VolumeSlider,
                                });
                                if let Some(pop_arc) = pop_weak.upgrade()
                                    && let Ok(pop) = pop_arc.try_lock()
                                {
                                    pop.sync_dismiss_guard_paused(&rt_ev);
                                }
                                if let Some(sub_up) = sub_for_hook.upgrade()
                                    && let Ok(sub_locked) = sub_up.lock()
                                    && let Err(err) = sub_locked.begin_drag_capture()
                                {
                                    eprintln!(
                                        "[shell-app] Popover begin_drag_capture failed: {err}"
                                    );
                                }
                                rt_ev.popover_handle.update(move |st, _| {
                                    st.set_active_slider_drag(true);
                                });
                                rt_ev.apply_user_volume_input(scalar, true);
                            }
                        }
                        MenuSurfaceEvent::MouseMove {
                            client_x,
                            left_button_down,
                            ..
                        } => {
                            if rt_ev.menu_session_active_drag() == Some(DragTarget::VolumeSlider) {
                                if left_button_down {
                                    let eff_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                                    let win_x_dip = client_x as f32 / eff_scale;
                                    let rect_opt =
                                        *slider_cache.lock().unwrap_or_else(|e| e.into_inner());
                                    if let Some(rect) = rect_opt {
                                        // Map X ONLY during active volume slider drag (ignore Y completely).
                                        let scalar =
                                            volume_scalar_from_slider_rect_x_dip(rect, win_x_dip);
                                        rt_ev.popover_handle.update_if(|st, _| {
                                            if st.active_slider_drag {
                                                false
                                            } else {
                                                st.set_active_slider_drag(true);
                                                true
                                            }
                                        });
                                        rt_ev.apply_user_volume_input(scalar, true);
                                    }
                                } else {
                                    let pop_up = pop_weak.upgrade();
                                    let sub_up = sub_for_hook.upgrade();
                                    finish_volume_slider_drag(
                                        &rt_ev,
                                        pop_up.as_ref(),
                                        sub_up.as_ref(),
                                    );
                                }
                            } else if rt_ev.is_control_center_open()
                                && slider_cache
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .is_none()
                            {
                                let cache_fill = Arc::clone(&slider_cache);
                                rt_ev.popover_handle.update(move |st, _| {
                                    if let Some(r) = st.volume_slider_rect_in_window_dip() {
                                        *cache_fill.lock().unwrap_or_else(|e| e.into_inner()) =
                                            Some(r);
                                    }
                                });
                            }
                        }
                        MenuSurfaceEvent::MouseUp { msg: 0x0202, .. }
                        | MenuSurfaceEvent::CaptureChanged => {
                            let is_active_slider =
                                rt_ev.menu_session_active_drag() == Some(DragTarget::VolumeSlider);
                            if is_active_slider || rt_ev.is_control_center_open() {
                                let pop_up = pop_weak.upgrade();
                                let sub_up = sub_for_hook.upgrade();
                                if is_active_slider {
                                    finish_volume_slider_drag(
                                        &rt_ev,
                                        pop_up.as_ref(),
                                        sub_up.as_ref(),
                                    );
                                } else {
                                    if let Some(sub) = sub_up.as_ref()
                                        && let Ok(sub_locked) = sub.lock()
                                    {
                                        sub_locked.end_drag_capture();
                                    }
                                    rt_ev.popover_handle.update_if(|st, _| {
                                        if st.active_slider_drag {
                                            st.set_active_slider_drag(false);
                                            true
                                        } else {
                                            false
                                        }
                                    });
                                }
                            }
                        }
                        MenuSurfaceEvent::MouseLeave => {
                            rt_ev.popover_handle.update_if(|st, tx| {
                                if (st.hovered_menu_index.is_some()
                                    || st.hovered_submenu_item_index.is_some())
                                    && !st.active_slider_drag
                                {
                                    st.hovered_menu_index = None;
                                    st.hovered_submenu_item_index = None;
                                    tx.instant();
                                    true
                                } else {
                                    false
                                }
                            });
                        }
                        MenuSurfaceEvent::StateUpdated => {
                            if rt_ev.is_control_center_open() {
                                let cache_fill = Arc::clone(&slider_cache);
                                rt_ev.popover_handle.update(move |st, _| {
                                    if let Some(r) = st.volume_slider_rect_in_window_dip() {
                                        *cache_fill.lock().unwrap_or_else(|e| e.into_inner()) =
                                            Some(r);
                                    }
                                });
                            } else {
                                rt_ev.popover_handle.wake();
                            }
                        }
                        _ => {}
                    }
                });
                if let Ok(sub_locked) = sub_arc.lock() {
                    sub_locked.set_event_hook(Some(event_hook));
                }
                self.surface_subclass = Some(sub_arc);
            }
            Err(err) => eprintln!("[shell-app] Popover MenuSurfaceSubclass failed: {err}"),
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd);

        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover()) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Popover HostBackdrop fell back to raw HostBackdropBrush"
                    );
                }
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Popover HostBackdropController failed: {err}"),
        }

        if let Some(pending) = self.pending_show.take()
            && pending.dismiss_generation == self.dismiss_generation
        {
            self.present_on_live_hwnd(pending, runtime, self_arc);
        } else if self.active_source.is_none() {
            // Stale creation: popover was already closed before `Host::create` ran.
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.popover_handle.hide();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` destroys the
    /// hidden Win32 HWND + DX12 SwapChain, detaching Win32 subclasses & `HostBackdrop` cleanly.
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        let old_hwnd = self.hwnd;
        self.dismiss_guard = None;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        self.deferred_release_at = None;
        runtime.set_popover_hwnd(0);
        runtime.set_tooltip_release_delay(None);
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    /// Periodic hook (called from the status ticker once the tooltip release deadline is due)
    /// that completes deferred GPU release after a tray tooltip stays hidden past
    /// [`TOOLTIP_RELEASE_DEBOUNCE_MS`].
    pub fn poll_deferred_release(&mut self, runtime: &ShellRuntime) {
        if self.release_on_close
            && self.active_source.is_none()
            && self.pending_show.is_none()
            && self.hwnd != 0
            && self
                .deferred_release_at
                .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.deferred_release_at = None;
            runtime.set_tooltip_release_delay(None);
            runtime.popover_handle.hide();
        }
    }

    /// Returns `true` while any popover is currently visible.
    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.active_source.is_some()
    }

    /// Returns `true` if the most recent trigger interaction toggled an open popover closed.
    #[allow(dead_code)]
    pub fn is_toggle_consumed(&self) -> bool {
        self.consumed_toggle
    }

    /// Returns `true` while the Control Center popover is open (enables live GSMTC media polling
    /// and suppresses Volume HUD).
    #[allow(dead_code)]
    pub fn is_control_center_open(&self) -> bool {
        matches!(
            self.active_source,
            Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter))
        )
    }

    /// Returns `true` while the standalone MenuBar Network Switcher popover is open.
    #[allow(dead_code)]
    pub fn is_network_menu_open(&self) -> bool {
        matches!(
            self.active_source,
            Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network))
        )
    }

    /// Returns `true` while any Dock-anchored popover (app context menu, Window Fan, Downloads
    /// Stack, Settings, or Recycle Bin) is open.
    #[allow(dead_code)]
    pub fn is_dock_popover_open(&self) -> bool {
        self.active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_dock_popover)
    }

    /// Returns `true` while a hover-dwell [`ActivePopoverSource::DockWindowFan`] flyout is visible.
    #[allow(dead_code)]
    pub fn is_window_fan_open(&self) -> bool {
        self.active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan)
    }

    /// Returns `true` when any non-Window-Fan, non-tooltip popover (context menu, Control Center,
    /// Downloads Stack, etc.) is currently open.
    #[allow(dead_code)]
    pub fn is_non_fan_popover_open(&self) -> bool {
        self.active_source
            .as_ref()
            .is_some_and(|s| !s.is_window_fan() && !s.is_tooltip())
    }

    /// Returns the monitor metrics associated with the currently open popover, if any.
    pub fn active_monitor_metrics(&self) -> Option<MonitorMetrics> {
        self.last_monitor_ctx.map(|c| c.monitor)
    }

    /// Returns the `HMONITOR` handle associated with the currently open popover, if any.
    pub fn active_monitor_id(&self) -> Option<isize> {
        self.last_monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
    }

    /// Closes the popover only when it is currently displaying a [`ActivePopoverSource::DockWindowFan`].
    #[allow(dead_code)]
    pub fn close_window_fan_only(&mut self, runtime: &ShellRuntime) {
        if self.is_window_fan_open() {
            self.close(runtime);
        }
    }

    /// Returns the active MenuBar trigger kind if a MenuBar dropdown / Control Center / About PC
    /// popover is currently open (returns `None` for Dock popovers and tray tooltips).
    pub fn active_menubar_trigger(&self) -> Option<MenuBarTriggerKind> {
        self.active_source
            .as_ref()
            .and_then(ActivePopoverSource::menubar_trigger_kind)
    }

    fn hide_and_release_native(&mut self, runtime: &ShellRuntime, defer_gpu_release: bool) {
        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.end_drag_capture();
            sub.set_interactive_client_rect(None);
        }
        if self.hwnd != 0
            && let Err(err) = hide_overlay_window(self.hwnd, self.backdrop.as_mut())
        {
            eprintln!("[shell-app] Popover hide_overlay_window failed: {err}");
        }
        if !self.release_on_close {
            runtime.set_tooltip_release_delay(None);
            runtime.popover_handle.hide();
        } else if defer_gpu_release && self.hwnd != 0 {
            // Visually hidden immediately; defer DX12 SwapChain teardown briefly so sliding
            // horizontally across adjacent tray icons reuses the live surface without GPU thrash.
            self.deferred_release_at =
                Some(Instant::now() + Duration::from_millis(TOOLTIP_RELEASE_DEBOUNCE_MS));
            runtime.set_tooltip_release_delay(Some(TOOLTIP_RELEASE_DEBOUNCE_MS));
        } else {
            self.deferred_release_at = None;
            runtime.set_tooltip_release_delay(None);
            // Always route hide/release strictly through `AppHandle` (`on_window_released`
            // detaches `backdrop` / `surface_subclass` / `hwnd` when `Host::release()` runs).
            runtime.popover_handle.hide();
        }
    }

    fn close_inner(&mut self, runtime: &ShellRuntime, defer_gpu_release: bool, hard_hide: bool) {
        let _stage = enter_ui_stage(UiStage::PopoverClose);
        let was_open = self.active_source.is_some()
            || self.pending_show.is_some()
            || (self.hwnd != 0 && (!defer_gpu_release || self.deferred_release_at.is_none()));
        let was_window_fan = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan);
        let was_tooltip_only = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_tooltip)
            && !runtime.is_menubar_popover_open();
        self.active_source = None;
        self.active_content = None;
        self.active_card_rect_px = None;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = None;
        self.active_dismiss_target = None;
        self.last_monitor_ctx = None;
        *self.slider_rect_win_dip.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.pending_show = None;
        self.last_hover_switch_at = None;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        self.tooltip_generation = self.tooltip_generation.wrapping_add(1);
        self.dismiss_guard = None;
        runtime.set_popover_open(false, false);
        runtime.set_menubar_popover_open(false);
        runtime.set_control_center_open(false);
        runtime.set_network_menu_open(false);
        runtime.set_notification_center_open(false);
        runtime.clear_cc_transient_sheet_state();
        if let Some(hub) = runtime.os_services_hub() {
            hub.stop_bluetooth_nearby_scan();
        }
        self.set_keyboard_focusable(false);
        if was_window_fan {
            runtime.dismiss_window_fan_visit();
        }
        if !was_tooltip_only && runtime.menu_session_state() != MenuSessionState::ClosingPress {
            runtime.force_close_menu_session();
        }

        if was_open {
            self.hide_and_release_native(runtime, defer_gpu_release);
            if hard_hide {
                runtime.popover_handle.update(|state, tx| {
                    state.hard_hide();
                    tx.instant();
                });
            } else {
                runtime.popover_handle.update(|state, _| {
                    state.close();
                });
            }
        }
        runtime.broadcast_to_all_menubars_if(|state| {
            if state.active_trigger.is_some() {
                state.active_trigger = None;
                true
            } else {
                false
            }
        });
    }

    /// Temporarily toggles `WS_EX_NOACTIVATE` on `PopoverWindow` so inline Wi-Fi password
    /// entry inside the Control Center floating sheet receives keyboard input cleanly, restoring
    /// non-activating overlay behavior immediately when the password field closes.
    pub fn set_keyboard_focusable(&self, focusable: bool) {
        if self.hwnd == 0 {
            return;
        }
        let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return;
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let next_ex = if focusable {
                ex & !(WS_EX_NOACTIVATE.0 as i32)
            } else {
                ex | (WS_EX_NOACTIVATE.0 as i32)
            };
            if next_ex != ex {
                let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, next_ex);
            }
            if focusable {
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(Some(hwnd));
            }
        }
    }

    fn rearm_dismiss_guard(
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
        let self_weak = Arc::downgrade(self_arc);
        let runtime_clone = Arc::clone(runtime);
        let rt_alt = Arc::clone(runtime);
        let rearm_target = effective_target.clone();
        let on_dismiss = Arc::new(move || {
            let weak_ui = self_weak.clone();
            let rt_ui = Arc::clone(&runtime_clone);
            let target_ui = rearm_target.clone();
            let escape_pressed = unsafe {
                ((GetAsyncKeyState(i32::from(VK_ESCAPE.0)) as u16) & 0x8000) != 0
            };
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
                if escape_pressed && state.handle_escape_key(Some(tx)) {
                    if let Some(ctrl_arc) = weak_ui.upgrade()
                        && let Ok(mut ctrl) = ctrl_arc.lock()
                        && ctrl.dismiss_generation == expected_gen
                    {
                        ctrl.rearm_dismiss_guard(&rt_ui, &ctrl_arc, target_ui);
                    }
                    return;
                }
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
        let paused = self.should_pause_dismiss_guard(runtime);
        let dismiss_options = OutsideClickDismissOptions {
            dismiss_on_escape: true,
            initially_paused: paused,
            on_alt_changed: Some(Arc::new(move |alt_down| {
                rt_alt.set_option_alt_held(alt_down);
            })),
        };
        if let Ok(guard) = OutsideClickDismissGuard::start_with_callbacks(
            effective_target,
            dismiss_options,
            on_dismiss,
        ) {
            guard.set_paused(paused);
            self.dismiss_guard = Some(guard);
        }
    }

    /// Closes the popover, releases `OutsideClickDismissGuard`, hides (and in live mode releases)
    /// the overlay SwapChain + `HostBackdrop`, updates `ShellRuntime::set_popover_open(false, false)`,
    /// and clears the MenuBar's active trigger highlight.
    pub fn close(&mut self, runtime: &ShellRuntime) {
        self.close_inner(runtime, false, false);
    }

    /// Closes the popover only when it is currently showing a lightweight tray hover tooltip
    /// (hides visually right away and debounces DX12 SwapChain release by `1.2s`).
    pub fn close_tooltip_only(&mut self, runtime: &ShellRuntime) {
        if self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_tooltip)
        {
            self.close_inner(runtime, true, false);
        }
    }

    /// Hard-hides the popover in `0 ms` strictly when it is currently displaying (or queued to
    /// display) an [`ActivePopoverSource::TrayTooltip`]: immediately invokes `hide_overlay_window`
    /// and [`shell_ui::PopoverState::hard_hide`] (`visible == false && enter_opacity == 0.0` on
    /// the same frame with zero `80/90 ms` close fade-out). Never disturbs Control Center,
    /// Spotlight, or context menus.
    pub fn close_tooltip_hard(&mut self, runtime: &ShellRuntime) {
        if let Some(ref active) = self.active_source {
            if !active.is_tooltip() {
                return;
            }
            self.close_inner(runtime, true, true);
        } else {
            self.tooltip_generation = self.tooltip_generation.wrapping_add(1);
            if self
                .pending_show
                .as_ref()
                .is_some_and(|p| p.source.is_tooltip())
            {
                self.close_inner(runtime, true, true);
            }
        }
    }

    /// Hard-hides the MenuBar external network hover focus-tooltip strictly when it is currently
    /// displaying [`MENUBAR_NETWORK_TOOLTIP_ID`], leaving third-party tray tooltips and any open
    /// `NetworkMenu` / Control Center / menu popovers completely untouched.
    pub fn close_network_tooltip_hard(&mut self, runtime: &ShellRuntime) {
        let is_net_tip = |src: &ActivePopoverSource| {
            matches!(src, ActivePopoverSource::TrayTooltip(id) if id == MENUBAR_NETWORK_TOOLTIP_ID)
        };
        if let Some(ref active) = self.active_source {
            if is_net_tip(active) {
                self.close_inner(runtime, true, true);
            }
        } else if self
            .pending_show
            .as_ref()
            .is_some_and(|p| is_net_tip(&p.source))
        {
            self.close_inner(runtime, true, true);
        }
    }

    /// Opens or toggles a popover anchored at `anchor` with `content` strictly on pointer-down
    /// (`WM_LBUTTONDOWN` for MenuBar triggers) or context menu trigger.
    ///
    /// If `source` matches the currently open `active_source` (and was not just switched via
    /// Hover-to-Switch within the click grace window), closes the popover (Toggle Off) and marks
    /// `consumed_toggle = true` for that press cycle (never reopening on `WM_LBUTTONUP`).
    #[allow(dead_code)]
    pub fn open_or_toggle(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        content: PopoverContent,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.open_or_toggle_on_monitor(source, anchor, None, content, runtime, self_arc);
    }

    /// Monitor-aware variant of [`Self::open_or_toggle`] anchoring Dock popovers onto a specific
    /// monitor's bounds and DPI scale (supporting mixed-DPI multi-monitor secondary Docks).
    pub fn open_or_toggle_on_monitor(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let hover_elapsed_ms = self
            .last_hover_switch_at
            .map(|t| t.elapsed().as_millis() as u64);
        match decide_toggle_transition(self.active_source.as_ref(), &source, hover_elapsed_ms) {
            PopoverToggleDecision::KeepOpenAfterHoverSwitch => {
                self.last_hover_switch_at = None;
                self.consumed_toggle = false;
            }
            PopoverToggleDecision::ToggleOff => {
                self.close(runtime);
                self.consumed_toggle = true;
            }
            PopoverToggleDecision::Open => {
                self.last_hover_switch_at = None;
                self.consumed_toggle = false;
                let animate = self
                    .active_source
                    .as_ref()
                    .is_none_or(ActivePopoverSource::is_tooltip);
                self.show_content_on_monitor(
                    source,
                    anchor,
                    monitor_ctx,
                    content,
                    animate,
                    true,
                    runtime,
                    self_arc,
                );
            }
        }
    }

    /// Shows a lightweight tray tooltip bubble below a MenuBar system tray icon without overriding
    /// any open MenuBar menu, Control Center, or Dock context menu.
    #[allow(dead_code)]
    pub fn show_tray_tooltip(
        &mut self,
        tray_id: String,
        tooltip: String,
        anchor_x_dip: f32,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_tray_tooltip_on_monitor(tray_id, tooltip, anchor_x_dip, None, runtime, self_arc);
    }

    /// Monitor-aware variant of [`Self::show_tray_tooltip`].
    pub fn show_tray_tooltip_on_monitor(
        &mut self,
        tray_id: String,
        tooltip: String,
        anchor_x_dip: f32,
        monitor_ctx: Option<PopoverMonitorContext>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let trimmed = tooltip.trim();
        if trimmed.is_empty() {
            self.close_tooltip_only(runtime);
            return;
        }
        if let Some(ref active) = self.active_source {
            if !active.is_tooltip() {
                return;
            }
            if *active == ActivePopoverSource::TrayTooltip(tray_id.clone())
                && self.last_monitor_ctx.map(|c| c.monitor_id)
                    == monitor_ctx.map(|c| c.monitor_id)
                && self
                    .active_content
                    .as_ref()
                    .is_some_and(|c| matches!(c, PopoverContent::Tooltip(prev) if prev == trimmed))
            {
                return;
            }
        }
        let content = PopoverContent::Tooltip(trimmed.to_string());
        let (tip_w, _) = compute_popover_size_dip(&content);
        let anchor = PopoverAnchor::BelowMenuBar {
            anchor_x_dip: (anchor_x_dip - tip_w * 0.5).max(6.0),
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        };
        if self.hwnd != 0 {
            let expected_tip_gen = self.tooltip_generation;
            let self_weak: Weak<Mutex<Self>> = Arc::downgrade(self_arc);
            let rt_ui = Arc::clone(runtime);
            let arc_ui = Arc::clone(self_arc);
            let source = ActivePopoverSource::TrayTooltip(tray_id);
            let was_visible = self.active_source.is_some();
            runtime.popover_handle.update(move |state, _| {
                let Some(ctrl_arc) = self_weak.upgrade() else {
                    return;
                };
                let Ok(mut ctrl) = ctrl_arc.lock() else {
                    return;
                };
                if ctrl.tooltip_generation != expected_tip_gen {
                    return;
                }
                if let Some(ref active) = ctrl.active_source
                    && !active.is_tooltip()
                {
                    return;
                }
                if was_visible && ctrl.active_source.is_none() {
                    return;
                }
                let animate = ctrl.active_source.is_none();
                ctrl.show_content_with_state(
                    Some(state),
                    source,
                    anchor,
                    monitor_ctx,
                    content,
                    animate,
                    false,
                    &rt_ui,
                    &arc_ui,
                );
            });
            return;
        }

        let animate = self.active_source.is_none();
        self.show_content_on_monitor(
            ActivePopoverSource::TrayTooltip(tray_id),
            anchor,
            monitor_ctx,
            content,
            animate,
            false,
            runtime,
            self_arc,
        );
    }

    /// Transitions the currently open popover in-place to the About This PC card.
    pub fn switch_to_about_pc(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let anchor = self.last_anchor.unwrap_or(PopoverAnchor::BelowMenuBar {
            anchor_x_dip: 8.0,
            menubar_height_dip: MENUBAR_HEIGHT_DIP,
        });
        let content = PopoverContent::AboutPc(build_about_pc_state(runtime.locale(), runtime));
        self.show_content(
            ActivePopoverSource::AboutPc,
            anchor,
            content,
            true,
            true,
            runtime,
            self_arc,
        );
    }

    /// Rebuilds and resizes any currently open popover (`ControlCenter`, `AboutPc`, `Menu`) in-place
    /// when `locale` changes without restarting the entrance spring animation.
    pub fn refresh_open_for_locale(
        &mut self,
        locale: UiLocale,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let (Some(source), Some(anchor)) = (self.active_source.clone(), self.last_anchor) else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;

        let next_content = match &source {
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::AppleMenu) => {
                build_apple_popover_content(locale, &self.launcher_hotkey_label, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu) => {
                build_window_popover_content(locale, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::WorkspaceMenu) => {
                build_workspace_popover_content(locale, &self.launcher_hotkey_label, runtime)
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter) => {
                PopoverContent::ControlCenter(build_control_center_state(runtime))
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network) => {
                let preserved_tab = match &self.active_content {
                    Some(PopoverContent::NetworkMenu(prev)) => prev.active_tab,
                    _ => build_network_menu_state(runtime).active_tab,
                };
                PopoverContent::NetworkMenu(NetworkMenuState {
                    active_tab: preserved_tab,
                    cc: build_control_center_state(runtime),
                })
            }
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock) => {
                PopoverContent::NotificationCenter(build_notification_center_state(runtime))
            }
            ActivePopoverSource::AboutPc => {
                PopoverContent::AboutPc(build_about_pc_state(locale, runtime))
            }
            ActivePopoverSource::DockApp(app_id) => {
                let Some(content) = build_dock_app_menu_content(app_id, locale, runtime) else {
                    return;
                };
                content
            }
            ActivePopoverSource::DockWindowFan(app_id) => {
                let Some((content, targets)) = build_window_fan_content(app_id, locale, runtime)
                else {
                    self.close(runtime);
                    return;
                };
                let req_id = runtime.next_fan_request_id();
                self.show_content_on_monitor(
                    source,
                    anchor,
                    saved_monitor_ctx,
                    content,
                    false,
                    true,
                    runtime,
                    self_arc,
                );
                spawn_window_fan_thumbnail_worker(req_id, targets, Arc::clone(runtime));
                return;
            }
            ActivePopoverSource::DockAppsLauncherMenu => build_apps_launcher_menu_content(locale),
            ActivePopoverSource::DockDownloadsStack => {
                let folder_override = runtime.downloads_folder_override();
                let rt_bg = Arc::clone(runtime);
                let pop_bg = Arc::clone(self_arc);
                crate::os_services::thread_pool::submit_mta(move || {
                    let content =
                        build_downloads_stack_content(folder_override.as_deref(), locale);
                    let rt_ui = Arc::clone(&rt_bg);
                    let pop_ui = Arc::clone(&pop_bg);
                    rt_bg.menubar_handle.update(move |_, _| {
                        if let Ok(mut ctrl) = pop_ui.lock()
                            && ctrl.active_source
                                == Some(ActivePopoverSource::DockDownloadsStack)
                            && let Some(cur_anchor) = ctrl.last_anchor
                        {
                            let cur_mon = ctrl.last_monitor_ctx;
                            ctrl.show_content_on_monitor(
                                ActivePopoverSource::DockDownloadsStack,
                                cur_anchor,
                                cur_mon,
                                content,
                                false,
                                true,
                                &rt_ui,
                                &pop_ui,
                            );
                        }
                    });
                    rt_bg.wake_menubar_surface();
                });
                return;
            }
            ActivePopoverSource::DockDownloadsStackMenu => {
                build_downloads_stack_menu_content(locale)
            }
            ActivePopoverSource::DockRecycleBin => build_recycle_bin_menu_content(locale, runtime),
            ActivePopoverSource::DockSettings => build_dock_settings_menu_content(locale, runtime),
            ActivePopoverSource::TrayTooltip(_) => {
                return;
            }
        };

        self.show_content_on_monitor(
            source,
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }

    /// Rebuilds the Recycle Bin context menu in place if it is currently open so item counts and
    /// `"Empty Trash…"` enabled state update live when files are dropped into or emptied from Trash.
    pub fn refresh_recycle_bin_if_open(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source == Some(ActivePopoverSource::DockRecycleBin) {
            self.refresh_open_for_locale(runtime.locale(), runtime, self_arc);
        }
    }

    /// Rebuilds and resizes an already-open Control Center popover in place without replaying the
    /// entrance animation (called outside `popover_handle.update`).
    #[allow(dead_code)]
    pub fn refresh_open_control_center_in_place(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.refresh_open_control_center_in_place_with_state(None, runtime, self_arc);
    }

    /// Rebuilds and resizes an already-open Control Center popover in place, optionally reusing a
    /// mutable [`shell_ui::PopoverState`] reference when invoked inside `popover_handle.update`.
    ///
    /// When the computed size is unchanged, updates `ControlCenterState` in place without moving
    /// the HWND; when expanded/collapsed (e.g. Sound outputs switcher or async brightness card
    /// arrival), resizes the HWND, `HostBackdrop`, and hit regions smoothly with `animate = false`.
    pub fn refresh_open_control_center_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter))
        {
            return;
        }
        let Some(anchor) = self.last_anchor else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;
        let next_cc = build_control_center_state(runtime);
        let next_content = PopoverContent::ControlCenter(next_cc.clone());
        let next_size = compute_popover_size_dip(&next_content);
        let prev_size = self.active_content.as_ref().map(compute_popover_size_dip);
        if prev_size == Some(next_size) {
            if let Some(st) = state {
                st.update_control_center(next_cc);
            } else {
                runtime.popover_handle.update(move |st, _| {
                    st.update_control_center(next_cc);
                });
            }
            self.active_content = Some(next_content);
            return;
        }
        *self
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.show_content_with_state(
            state,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter),
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }

    /// Updates an already-open standalone MenuBar Network Switcher popover in-place without
    /// replaying the entrance animation or resetting the active `[ Wireless | Wired ]` tab.
    pub fn refresh_open_network_menu_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network)) {
            return;
        }
        let next_cc = build_control_center_state(runtime);
        if let Some(st) = state {
            st.update_network_menu(next_cc.clone());
        } else {
            let push_cc = next_cc.clone();
            runtime.popover_handle.update(move |st, _| {
                st.update_network_menu(push_cc);
            });
        }
        if let Some(PopoverContent::NetworkMenu(ref mut prev)) = self.active_content {
            prev.cc = next_cc;
        }
    }

    /// Rebuilds and resizes an already-open Notification Center popover in place without
    /// replaying the entrance animation (called outside `popover_handle.update`).
    pub fn refresh_open_notification_center_in_place(
        &mut self,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.refresh_open_notification_center_in_place_with_state(None, runtime, self_arc);
    }

    /// Rebuilds and resizes an already-open Notification Center popover in place, optionally
    /// reusing a mutable [`shell_ui::PopoverState`] reference when invoked inside
    /// `popover_handle.update`.
    pub fn refresh_open_notification_center_in_place_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.active_source != Some(ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock)) {
            return;
        }
        let Some(anchor) = self.last_anchor else {
            return;
        };
        let saved_monitor_ctx = self.last_monitor_ctx;
        let next_nc = build_notification_center_state(runtime);
        let next_content = PopoverContent::NotificationCenter(next_nc.clone());
        let next_size = compute_popover_size_dip(&next_content);
        let prev_size = self.active_content.as_ref().map(compute_popover_size_dip);
        if prev_size == Some(next_size) {
            if let Some(st) = state {
                st.update_notification_center(next_nc);
            } else {
                runtime.popover_handle.update(move |st, _| {
                    st.update_notification_center(next_nc);
                });
            }
            self.active_content = Some(next_content);
            return;
        }
        self.show_content_with_state(
            state,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock),
            anchor,
            saved_monitor_ctx,
            next_content,
            false,
            true,
            runtime,
            self_arc,
        );
    }


    #[allow(clippy::too_many_arguments)]
    fn show_content(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_content_on_monitor(
            source,
            anchor,
            None,
            content,
            animate_entrance,
            needs_dismiss_guard,
            runtime,
            self_arc,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_content_on_monitor(
        &mut self,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.show_content_with_state(
            None,
            source,
            anchor,
            monitor_ctx,
            content,
            animate_entrance,
            needs_dismiss_guard,
            runtime,
            self_arc,
        );
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)]
    fn show_content_with_state(
        &mut self,
        state: Option<&mut shell_ui::PopoverState>,
        source: ActivePopoverSource,
        anchor: PopoverAnchor,
        monitor_ctx: Option<PopoverMonitorContext>,
        content: PopoverContent,
        animate_entrance: bool,
        needs_dismiss_guard: bool,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        let _stage = enter_ui_stage(UiStage::PopoverShow);
        self.deferred_release_at = None;
        runtime.set_tooltip_release_delay(None);
        self.consumed_toggle = false;

        // When Hover-to-Switch or in-place resize updates an already-open popover with an active
        // dismiss guard, reuse that guard in-place via `update_target` without tearing down and
        // respawning the low-level mouse/keyboard hook thread.
        let reuse_guard = needs_dismiss_guard
            && self.hwnd != 0
            && self
                .dismiss_guard
                .as_ref()
                .is_some_and(|g| !g.is_dismissed());
        if !reuse_guard {
            self.dismiss_guard = None;
            self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        }
        let expected_gen = self.dismiss_generation;

        let size_dip = compute_popover_size_dip(&content);
        let corner_radius_dip = popover_corner_radius_dip(&content);
        let menubar_trigger = source.menubar_trigger_kind();
        let is_dock_popover = source.is_dock_popover();

        let active_locale = runtime.locale();
        let active_alt = is_alt_key_down();
        runtime.set_option_alt_held(active_alt);
        let active_rm = runtime.effective_reduce_motion();
        let active_rt = runtime.effective_reduce_transparency();
        let active_cfg = runtime.current_motion_config();
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let (pre_monitor, pre_scale) = monitor_ctx
            .map(|c| (c.monitor_bounds_px(), c.dpi_scale()))
            .unwrap_or_else(|| {
                (
                    get_primary_monitor_bounds_px(),
                    (runtime.current_layout().scale as f32).max(0.5),
                )
            });
        let parent_card_rect_px = compute_popover_rect_px(anchor, size_dip, pre_monitor, pre_scale);
        let max_sub_w = compute_max_submenu_width_dip(&content);
        let submenu_side = if max_sub_w > 0.0 {
            let right_avail_dip = (pre_monitor.right - parent_card_rect_px.right) as f32 / pre_scale;
            let left_avail_dip = (parent_card_rect_px.left - pre_monitor.left) as f32 / pre_scale;
            if right_avail_dip < max_sub_w + POPOVER_SUBMENU_GAP_DIP + 4.0
                && left_avail_dip > right_avail_dip
            {
                MenuSubmenuSide::Left
            } else {
                MenuSubmenuSide::Right
            }
        } else {
            MenuSubmenuSide::Right
        };
        let cached_content = content.clone();
        if let Some(state) = state {
            state.set_locale(active_locale);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.set_option_alt_held(active_alt);
            state.set_shadow_margin_dip(shadow_margin);
            state.set_submenu_side(submenu_side);
            if animate_entrance {
                state.open(content);
            } else {
                state.switch_content(content);
            }
        } else {
            runtime.popover_handle.update(move |state, _| {
                state.set_locale(active_locale);
                state.set_motion_config(active_cfg);
                state.set_reduce_motion(active_rm);
                state.set_reduce_transparency(active_rt);
                state.set_option_alt_held(active_alt);
                state.set_shadow_margin_dip(shadow_margin);
                state.set_submenu_side(submenu_side);
                if animate_entrance {
                    state.open(content);
                } else {
                    state.switch_content(content);
                }
            });
        }
        let active_mon_id = monitor_ctx
            .map(|c| c.monitor_id)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.broadcast_to_all_menubars_if(move |state| {
            let desired = if state.monitor_id == active_mon_id
                || (active_mon_id == 0 && state.monitor_id == 0)
            {
                menubar_trigger
            } else {
                None
            };
            if state.active_trigger != desired {
                state.active_trigger = desired;
                true
            } else {
                false
            }
        });

        let pending = PendingPopoverShow {
            source: source.clone(),
            anchor,
            monitor_ctx,
            size_dip,
            corner_radius_dip,
            needs_dismiss_guard,
            dismiss_generation: expected_gen,
        };

        let is_cc = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter)
        );
        let is_net_menu = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Network)
        );
        let is_nc = matches!(
            source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::Clock)
        );
        if is_cc || is_nc || is_net_menu {
            self.hide_volume_hud_now();
        }
        self.active_source = Some(source);
        self.active_content = Some(cached_content);
        self.active_submenu_side = submenu_side;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = Some(parent_card_rect_px);
        self.last_anchor = Some(anchor);
        self.last_monitor_ctx = monitor_ctx;
        runtime.set_popover_open(true, is_dock_popover);
        runtime.set_menubar_popover_open(menubar_trigger.is_some());
        runtime.set_control_center_open(is_cc);
        runtime.set_network_menu_open(is_net_menu);
        runtime.set_notification_center_open(is_nc);

        if self.hwnd == 0 {
            if !self.release_on_close {
                return;
            }
            let (monitor, est_scale) = monitor_ctx
                .map(|c| (c.monitor_bounds_px(), c.dpi_scale()))
                .unwrap_or_else(|| {
                    (
                        get_primary_monitor_bounds_px(),
                        (runtime.current_layout().scale as f32).max(0.5),
                    )
                });
            let card_rect_px = compute_popover_rect_px(anchor, size_dip, monitor, est_scale);
            let (outer_rect_px, _) = expand_card_rect_with_shadow_margin_px(
                card_rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                est_scale,
            );
            self.active_card_rect_px = Some(card_rect_px);
            self.pending_show = Some(pending);
            runtime
                .popover_handle
                .set_position((outer_rect_px.left, outer_rect_px.top));
            runtime.popover_handle.show();
            return;
        }

        // Route show through `AppHandle` to cancel any pending queued `Hide` before revealing.
        runtime.popover_handle.show();
        self.present_on_live_hwnd(pending, runtime, self_arc);
    }

    #[allow(clippy::too_many_lines)]
    fn present_on_live_hwnd(
        &mut self,
        pending: PendingPopoverShow,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        if self.hwnd == 0 {
            return;
        }

        let expected_gen = pending.dismiss_generation;
        let (monitor, scale, dismiss_layout, trigger_dock_hwnd, trigger_menubar_hwnd, trigger_monitor_id) =
            if let Some(ctx) = pending.monitor_ctx {
                let target_scale = ctx.dpi_scale();
                let current_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
                if (current_scale - target_scale).abs() > 1e-3 {
                    let _ = sync_window_dpi_scale(self.hwnd, ctx.monitor.dpi);
                }
                self.dpi_scale = target_scale;
                let mb_hwnd = if ctx.trigger_owner_hwnd != 0 && !pending.source.is_dock_popover() {
                    ctx.trigger_owner_hwnd
                } else {
                    runtime.menubar_hwnd_for_monitor(ctx.monitor_id)
                };
                (
                    ctx.monitor_bounds_px(),
                    target_scale,
                    ctx.dock_layout,
                    ctx.trigger_dock_hwnd,
                    mb_hwnd,
                    ctx.monitor_id,
                )
            } else {
                let cur_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
                self.dpi_scale = cur_scale;
                let default_layout = if pending.source.is_dock_popover() {
                    runtime.current_dock_layout()
                } else {
                    runtime.current_layout()
                };
                (
                    get_primary_monitor_bounds_px(),
                    cur_scale,
                    default_layout,
                    runtime.dock_hwnd(),
                    runtime.menubar_hwnd(),
                    runtime.primary_monitor_id(),
                )
            };
        let card_rect_px =
            compute_popover_rect_px(pending.anchor, pending.size_dip, monitor, scale);
        let (outer_rect_px, inner_card_client_rect_px) =
            expand_card_rect_with_shadow_margin_px(card_rect_px, POPOVER_SHADOW_MARGIN_DIP, scale);
        self.active_card_rect_px = Some(card_rect_px);
        self.active_parent_card_rect_px = Some(card_rect_px);
        self.active_submenu_card_rect_px = None;
        self.active_open_submenu = None;

        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.set_interactive_client_rect(Some(inner_card_client_rect_px));
        }

        let is_dock_popover = pending.source.is_dock_popover();
        let trigger_owner_hwnd = if is_dock_popover {
            trigger_dock_hwnd
        } else {
            trigger_menubar_hwnd
        };
        // Pass `popover_hwnd = 0` so `PopoverDismissTarget` resolves against `card_rect_px`
        // rather than the expanded 20 DIP shadow-margin window rect.
        let dismiss_target = build_popover_dismiss_target(
            0,
            card_rect_px,
            &pending.source,
            pending.anchor,
            trigger_owner_hwnd,
            trigger_monitor_id,
            dismiss_layout,
            scale,
        );
        self.active_dismiss_target = Some(dismiss_target.clone());

        let outer_w_dip = (outer_rect_px.width() as f32) / scale;
        let outer_h_dip = (outer_rect_px.height() as f32) / scale;
        let card_offset_dip = (
            (inner_card_client_rect_px.left as f32) / scale,
            (inner_card_client_rect_px.top as f32) / scale,
        );

        let _ = sync_window_click_through_ex_style(self.hwnd, pending.source.is_tooltip());
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect_px.left, outer_rect_px.top));
        }
        log_info(format!(
            "popover show gen={expected_gen} source={:?} card_rect=({}, {}, {}, {}) outer_rect=({}, {}, {}, {}) card_dip=({:.1}, {:.1}) scale={}",
            pending.source,
            card_rect_px.left,
            card_rect_px.top,
            card_rect_px.right,
            card_rect_px.bottom,
            outer_rect_px.left,
            outer_rect_px.top,
            outer_rect_px.right,
            outer_rect_px.bottom,
            pending.size_dip.0,
            pending.size_dip.1,
            self.dpi_scale
        ));
        let mut hidden_backdrop = None;
        let active_backdrop = if runtime.effective_reduce_transparency() {
            if let Some(bd) = self.backdrop.as_mut() {
                let _ = bd.hide();
            }
            &mut hidden_backdrop
        } else {
            &mut self.backdrop
        };
        if let Err(err) = show_popover_window_with_margin(
            self.hwnd,
            active_backdrop,
            outer_rect_px,
            card_offset_dip,
            pending.size_dip,
            pending.corner_radius_dip,
            self.dpi_scale,
        ) {
            eprintln!("[shell-app] show_popover_window_with_margin failed: {err}");
            self.active_card_rect_px = None;
            self.active_parent_card_rect_px = None;
            self.active_submenu_card_rect_px = None;
            self.active_open_submenu = None;
            self.active_dismiss_target = None;
            runtime.set_popover_open(false, false);
            runtime.set_menubar_popover_open(false);
            runtime.set_control_center_open(false);
            runtime.set_network_menu_open(false);
            runtime.set_notification_center_open(false);
            return;
        }

        if matches!(
            pending.source,
            ActivePopoverSource::MenuBar(MenuBarTriggerKind::ControlCenter)
        ) {
            *self
                .slider_rect_win_dip
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            let slider_cache = Arc::clone(&self.slider_rect_win_dip);
            runtime.popover_handle.update(move |st, _| {
                if let Some(r) = st.volume_slider_rect_in_window_dip() {
                    *slider_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                }
            });
            if let Some(ref sub_arc) = self.surface_subclass
                && let Ok(sub) = sub_arc.lock()
            {
                let _ = sub.post_state_updated();
            }
        } else {
            *self
                .slider_rect_win_dip
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
        }

        if pending.needs_dismiss_guard {
            if let Some(guard) = self.dismiss_guard.as_ref()
                && !guard.is_dismissed()
            {
                guard.update_target(dismiss_target);
                self.sync_dismiss_guard_paused(runtime);
            } else {
                let self_weak = Arc::downgrade(self_arc);
                let runtime_clone = Arc::clone(runtime);
                let rt_alt = Arc::clone(runtime);
                let rearm_target = dismiss_target.clone();
                let on_dismiss = Arc::new(move || {
                    let weak_ui = self_weak.clone();
                    let rt_ui = Arc::clone(&runtime_clone);
                    let target_ui = rearm_target.clone();
                    let escape_pressed = unsafe {
                        ((GetAsyncKeyState(i32::from(VK_ESCAPE.0)) as u16) & 0x8000) != 0
                    };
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
                let paused = self.should_pause_dismiss_guard(runtime);
                let dismiss_options = OutsideClickDismissOptions {
                    dismiss_on_escape: true,
                    initially_paused: paused,
                    on_alt_changed: Some(Arc::new(move |alt_down| {
                        rt_alt.set_option_alt_held(alt_down);
                    })),
                };

                match OutsideClickDismissGuard::start_with_callbacks(
                    dismiss_target,
                    dismiss_options,
                    on_dismiss,
                ) {
                    Ok(guard) => {
                        guard.set_paused(paused);
                        self.dismiss_guard = Some(guard);
                    }
                    Err(err) => {
                        eprintln!(
                            "[shell-app] OutsideClickDismissGuard::start_with_callbacks failed: {err}"
                        )
                    }
                }
            }
        } else {
            self.dismiss_guard = None;
        }
    }

    /// Closes the popover synchronously on the Rune UI thread when `PopoverState` is already
    /// borrowed inside `popover_handle.update(...)`.
    pub fn close_with_state(&mut self, state: &mut shell_ui::PopoverState, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::PopoverClose);
        let was_window_fan = self
            .active_source
            .as_ref()
            .is_some_and(ActivePopoverSource::is_window_fan);
        self.active_source = None;
        self.active_content = None;
        self.active_card_rect_px = None;
        self.active_open_submenu = None;
        self.active_submenu_card_rect_px = None;
        self.active_parent_card_rect_px = None;
        self.active_dismiss_target = None;
        self.last_monitor_ctx = None;
        *self
            .slider_rect_win_dip
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.pending_show = None;
        self.last_hover_switch_at = None;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        self.dismiss_guard = None;
        runtime.set_popover_open(false, false);
        runtime.set_menubar_popover_open(false);
        runtime.set_control_center_open(false);
        runtime.set_network_menu_open(false);
        runtime.set_notification_center_open(false);
        runtime.clear_cc_transient_sheet_state();
        if let Some(hub) = runtime.os_services_hub() {
            hub.stop_bluetooth_nearby_scan();
        }
        self.set_keyboard_focusable(false);
        if was_window_fan {
            runtime.dismiss_window_fan_visit();
        }
        if runtime.menu_session_state() != MenuSessionState::ClosingPress {
            runtime.force_close_menu_session();
        }

        self.hide_and_release_native(runtime, false);
        state.close();
        runtime.broadcast_to_all_menubars_if(|mb_state| {
            if mb_state.active_trigger.is_some() {
                mb_state.active_trigger = None;
                true
            } else {
                false
            }
        });
    }

    /// Resizes and repositions the shared `PopoverWindow` (`WM_NCHITTEST` interactive rects, dual
    /// `HostBackdrop` clip visuals, and `OutsideClickDismissGuard` bounds) when a cascading
    /// submenu opens or closes, keeping the parent card's screen origin invariant.
    ///
    /// Invoked from `PopoverState::on_submenu_changed`; MUST NEVER call `popover_handle.update`.
    pub fn sync_submenu_geometry(
        &mut self,
        open_submenu_index: Option<usize>,
        runtime: &ShellRuntime,
    ) {
        self.active_open_submenu = open_submenu_index;
        if self.hwnd == 0 {
            return;
        }
        let Some(ref content) = self.active_content else {
            return;
        };
        let Some(parent_screen_px) = self.active_parent_card_rect_px else {
            return;
        };
        let Some(layout) =
            compute_menu_submenu_layout_dip(content, open_submenu_index, self.active_submenu_side)
        else {
            return;
        };

        let scale = self.dpi_scale.max(0.5);
        let parent_off_x_px = (layout.parent_rect[0] * scale).round() as i32;
        let parent_off_y_px = (layout.parent_rect[1] * scale).round() as i32;
        let group_left = parent_screen_px.left - parent_off_x_px;
        let group_top = parent_screen_px.top - parent_off_y_px;
        let group_w_px = (layout.total_size.0 * scale).ceil().max(1.0) as i32;
        let group_h_px = (layout.total_size.1 * scale).ceil().max(1.0) as i32;
        let group_rect_px = RectPx::new(
            group_left,
            group_top,
            group_left + group_w_px,
            group_top + group_h_px,
        );
        let m = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let (outer_rect_px, inner_group_client_px) =
            expand_card_rect_with_shadow_margin_px(group_rect_px, m, scale);
        let m_dip_x = inner_group_client_px.left as f32 / scale;
        let m_dip_y = inner_group_client_px.top as f32 / scale;

        let rect_dip_to_client_px = |r: [f32; 4]| -> RectPx {
            RectPx::new(
                inner_group_client_px.left + (r[0] * scale).round() as i32,
                inner_group_client_px.top + (r[1] * scale).round() as i32,
                inner_group_client_px.left + ((r[0] + r[2]) * scale).ceil() as i32,
                inner_group_client_px.top + ((r[1] + r[3]) * scale).ceil() as i32,
            )
        };
        let client_to_screen_px = |rc: RectPx| -> RectPx {
            RectPx::new(
                outer_rect_px.left + rc.left,
                outer_rect_px.top + rc.top,
                outer_rect_px.left + rc.right,
                outer_rect_px.top + rc.bottom,
            )
        };

        let mut interactive_client_rects = Vec::with_capacity(3);
        let parent_client_px = rect_dip_to_client_px(layout.parent_rect);
        interactive_client_rects.push(parent_client_px);

        let corner_radius = popover_corner_radius_dip(content);
        let mut backdrop_regions = Vec::with_capacity(2);
        backdrop_regions.push((
            m_dip_x + layout.parent_rect[0],
            m_dip_y + layout.parent_rect[1],
            layout.parent_rect[2],
            layout.parent_rect[3],
            corner_radius,
        ));

        let submenu_screen_px = layout.submenu_rect.map(|sr| {
            let sr_client = rect_dip_to_client_px(sr);
            interactive_client_rects.push(sr_client);
            backdrop_regions.push((
                m_dip_x + sr[0],
                m_dip_y + sr[1],
                sr[2],
                sr[3],
                corner_radius,
            ));
            client_to_screen_px(sr_client)
        });
        let bridge_screen_px = layout.bridge_rect.map(|br| {
            let br_client = rect_dip_to_client_px(br);
            interactive_client_rects.push(br_client);
            client_to_screen_px(br_client)
        });

        self.active_card_rect_px = Some(parent_screen_px);
        self.active_submenu_card_rect_px = submenu_screen_px;

        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.set_interactive_client_rects(&interactive_client_rects);
        }

        let outer_w_dip = (outer_rect_px.width() as f32) / scale;
        let outer_h_dip = (outer_rect_px.height() as f32) / scale;
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect_px.left, outer_rect_px.top));
        }

        let mut hidden_backdrop = None;
        let active_backdrop = if runtime.effective_reduce_transparency() {
            if let Some(bd) = self.backdrop.as_mut() {
                let _ = bd.hide();
            }
            &mut hidden_backdrop
        } else {
            &mut self.backdrop
        };
        if let Err(err) = show_popover_window_with_regions(
            self.hwnd,
            active_backdrop,
            outer_rect_px,
            &backdrop_regions,
            self.dpi_scale,
        ) {
            eprintln!(
                "[shell-app] sync_submenu_geometry show_popover_window_with_regions failed: {err}"
            );
        }

        if let Some(ref mut target) = self.active_dismiss_target {
            target.fallback_popover_rect_px = parent_screen_px;
            let mut extras = Vec::with_capacity(2);
            if let Some(sub_px) = submenu_screen_px {
                extras.push(sub_px);
            }
            if let Some(br_px) = bridge_screen_px {
                extras.push(br_px);
            }
            target.extra_popover_rects_px = extras;
            if let Some(guard) = self.dismiss_guard.as_ref()
                && !guard.is_dismissed()
            {
                guard.update_target(target.clone());
            }
        }
    }

    pub fn launcher_hotkey_label(&self) -> &str {
        &self.launcher_hotkey_label
    }
}

