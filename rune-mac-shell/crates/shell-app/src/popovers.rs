//! Shared `PopoverWindow` lifecycle, localized macOS menu/Control Center/About PC builders,
//! `OutsideClickDismissGuard` management, live `UiLocale` switching, and Win32 action dispatch.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    BackdropStyle, HostBackdropController, MenuSurfaceEvent, MenuSurfaceSubclass, MonitorBoundsPx,
    OutsideClickDismissGuard, OutsideClickDismissOptions, PopoverAnchor, PopoverDismissTarget,
    RectPx, compute_popover_rect_px, compute_volume_hud_rect_px, configure_hud_overlay_window,
    configure_popover_window, expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale,
    get_primary_monitor_bounds_px, hide_overlay_window, hide_volume_hud_window, is_alt_key_down,
    local_dip_rect_to_screen_px, show_popover_window_with_margin, show_volume_hud_window,
    show_volume_hud_window_with_margin, sync_window_click_through_ex_style, sync_window_dpi_scale,
};
use shell_ui::{
    AboutPcState, AudioOutputDeviceItem, BluetoothDeviceViewItem, ControlCenterNetworkKind,
    ControlCenterSheetKind, ControlCenterState, DOCK_BOTTOM_MARGIN_DIP, DownloadsStackAction,
    DownloadsStackItem, EthernetAdapterViewItem, MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_W_DIP,
    MenuBarPopoverTrigger, MenuBarTriggerKind, MenuItemHit, NETWORK_POPOVER_WIDTH_DIP,
    NetworkMenuState, NetworkMenuTab, NotificationCenterState, NotificationItemView,
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent,
    PopoverMenuItem, RgbaImage, ShellAction, UiLocale, VOLUME_HUD_CORNER_RADIUS_DIP,
    VOLUME_HUD_HEIGHT_DIP, VOLUME_HUD_MARGIN_RIGHT_DIP, VOLUME_HUD_WIDTH_DIP,
    WINDOW_FAN_MAX_CARDS, WifiNetworkViewItem, WindowFanCard, build_apple_menu_items,
    build_apps_launcher_dock_menu, build_dock_settings_menu_full, build_downloads_stack_menu,
    build_trash_menu, build_window_menu_items, build_workspace_menu_items, compute_popover_size_dip,
    hit_test_menu_item_at, is_virtual_apps_launcher_id,
    menubar::{menubar_trigger_rects_dip, menubar_trigger_rects_dip_for_monitor},
    parse_downloads_stack_action, parse_window_fan_action, popover_corner_radius_dip,
};
use shell_win32::{
    DEFAULT_FOLDER_STACK_LIMIT, DesktopWindowPlacement, DockAppEntry, DockModifiers,
    DragTarget, MenuSessionEvent, MenuSessionState, MinAnimateSuppressor, MonitorMetrics,
    PinnedShortcut,
    PopoverReleaseHit, PopoverToggleDecision, Win32WindowActionOps,
    WindowActionOps, WindowResizeAnimator, capture_window_bgra, capture_window_rgba_thumbnail,
    close_all_windows, close_all_windows_for_app_hwnd, close_window,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms_from_rects,
    copy_text_to_clipboard, decide_toggle_transition, downscale_bgra_to_rgba_thumbnail,
    empty_recycle_bin, execute_dock_click, focus_specific_hwnd, force_quit_app,
    force_quit_app_by_hwnd, force_quit_window_process, hidden_app_hwnds, is_debug_log_enabled,
    is_hwnd_app_hidden, is_window_topmost, launch_new_window, list_recent_folder_items,
    lock_workstation, log_info, log_warn, minimize_all_windows_for_app_hwnd, minimize_window,
    open_path_safely, open_recycle_bin, open_settings_uri, open_system_information,
    open_system_settings, open_task_manager, pick_icon_file, query_monitor_metrics_for_hwnd,
    query_system_min_animate, query_system_reduce_motion,
    query_usable_desktop_rect_for_hwnd_on_active_dock, quit_app, resolve_downloads_folder,
    restore_or_reopen_hwnd, reveal_in_explorer, set_desktop_icons_visible,
    sleep_system, toggle_window_topmost,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, GetWindowRect, IsIconic, IsWindow, IsZoomed, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow,
    WS_EX_NOACTIVATE,
};

use crate::layout::{
    ShellWindowLayout, dock_resting_reserve_px_for_pill_height, menubar_height_px_for_scale,
};
use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;
use crate::watchdog::{UiStage, enter_ui_stage};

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
const MENUBAR_NETWORK_TOOLTIP_ID: &str = "__menubar_network__";

/// Builds a live [`PopoverDismissTarget`] referencing `popover_hwnd` (`GetWindowRect`) and the
/// active trigger button's physical screen rect(s) derived from `GetWindowRect(trigger_owner_hwnd)`.
#[allow(clippy::too_many_arguments)]
fn build_popover_dismiss_target(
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
            trigger_owner_hwnd,
            trigger_local_rects_dip,
            fallback_trigger_rects_px,
        }
    }
}

/// Applies `locale` across `ShellRuntime` (`settings.json` persistence, `MenuBar`, `Dock`,
/// `SpotlightIndexer`), `SpotlightController`, and any currently open `PopoverWindow`.
pub fn apply_locale_everywhere(
    locale: UiLocale,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    runtime.set_locale(locale);

    SpotlightController::refresh_locale_arc(spotlight, locale, runtime);

    if let Ok(mut pop) = popovers.lock() {
        pop.refresh_open_for_locale(locale, runtime, popovers);
    }
}

/// Maps `window_x_dip` across a cached Control Center slider rect `(x, y, w, h)` into `[0.0, 1.0]`
/// matching [`shell_ui::PopoverState::volume_scalar_from_window_x_dip`].
pub fn volume_scalar_from_slider_rect_x_dip(
    rect: (f32, f32, f32, f32),
    window_x_dip: f32,
) -> f32 {
    let (rx, _ry, rw, _rh) = rect;
    let thumb_size = 20.0_f32;
    let thumb_inset = 2.0_f32;
    let min_center = rx + thumb_inset + thumb_size * 0.5;
    let span = (rw - thumb_size - thumb_inset * 2.0).max(1.0);
    ((window_x_dip - min_center) / span).clamp(0.0, 1.0)
}

fn finish_volume_slider_drag(
    runtime: &Arc<ShellRuntime>,
    popovers: Option<&Arc<Mutex<PopoverController>>>,
    subclass: Option<&Arc<Mutex<MenuSurfaceSubclass>>>,
) {
    if let Some(subclass) = subclass
        && let Ok(sub) = subclass.lock()
    {
        sub.end_drag_capture();
    }
    runtime.popover_handle.update(|st, _| {
        st.set_active_slider_drag(false);
    });
    let _ = runtime.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: None,
        in_menubar: false,
        popover_hit: Some(PopoverReleaseHit::DisabledOrStaticArea),
    });
    if let Some(popovers) = popovers
        && let Ok(pop) = popovers.lock()
    {
        pop.sync_dismiss_guard_paused(runtime);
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
    active_source: Option<ActivePopoverSource>,
    active_content: Option<PopoverContent>,
    active_card_rect_px: Option<RectPx>,
    last_anchor: Option<PopoverAnchor>,
    last_monitor_ctx: Option<PopoverMonitorContext>,
    dismiss_generation: u64,
    tooltip_generation: u64,
    consumed_toggle: bool,
    last_hover_switch_at: Option<Instant>,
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

    /// Returns the currently displayed [`PopoverContent`], if any.
    #[allow(dead_code)]
    pub fn active_content(&self) -> Option<&PopoverContent> {
        self.active_content.as_ref()
    }

    /// Returns `true` when `(win_x_dip, win_y_dip)` in Popover-window DIPs falls inside the visible
    /// inner card bounds (excluding any transparent `20 DIP` shadow margin).
    pub fn is_window_point_in_card_dip(&self, win_x_dip: f32, win_y_dip: f32) -> bool {
        let Some(ref content) = self.active_content else {
            return false;
        };
        if !win_x_dip.is_finite() || !win_y_dip.is_finite() {
            return false;
        }
        let (cw, ch) = compute_popover_size_dip(content);
        let m = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let lx = win_x_dip - m;
        let ly = win_y_dip - m;
        lx >= 0.0 && lx <= cw && ly >= 0.0 && ly <= ch
    }

    /// Hit-tests the currently displayed menu at Popover-window DIP coordinates `(x_dip, y_dip)`.
    pub fn hit_test_active_menu(&self, x_dip: f32, y_dip: f32, alt_held: bool) -> Option<MenuItemHit> {
        let m = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        self.active_content
            .as_ref()
            .and_then(|c| hit_test_menu_item_at(c, x_dip - m, y_dip - m, alt_held))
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
                                if st.hovered_menu_index.is_some() && !st.active_slider_drag {
                                    st.hovered_menu_index = None;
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
            dismiss_target,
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
                build_apple_popover_content(locale, runtime)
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
    fn show_content_on_monitor(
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
        let cached_content = content.clone();
        if let Some(state) = state {
            state.set_locale(active_locale);
            state.set_motion_config(active_cfg);
            state.set_reduce_motion(active_rm);
            state.set_reduce_transparency(active_rt);
            state.set_option_alt_held(active_alt);
            state.set_shadow_margin_dip(shadow_margin);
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

    pub fn launcher_hotkey_label(&self) -> &str {
        &self.launcher_hotkey_label
    }
}

fn language_switch_menu_label(locale: UiLocale) -> &'static str {
    match locale {
        UiLocale::ZhCn => "切换为 English",
        UiLocale::EnUs => "Switch to 中文",
    }
}

fn build_apple_popover_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let mut items = build_apple_menu_items(locale, auto_hide);
    // Insert one-click language switch right alongside shell preferences.
    let insert_pos = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Action { id, .. } if id == "apple:autohide"))
        .map(|idx| idx + 1)
        .unwrap_or(items.len());
    items.insert(
        insert_pos,
        PopoverMenuItem::action("apple:toggle_lang", language_switch_menu_label(locale)),
    );
    PopoverContent::Menu { title: None, items }
}

fn build_window_popover_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let target_hwnd = runtime.active_foreground_target_hwnd();
    let has_target = target_hwnd.is_some();
    let topmost = target_hwnd.is_some_and(is_window_topmost);
    let items = build_window_menu_items(locale, has_target, topmost);
    PopoverContent::Menu { title: None, items }
}

fn build_workspace_popover_content(
    locale: UiLocale,
    hotkey_label: &str,
    runtime: &ShellRuntime,
) -> PopoverContent {
    let auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let desktop_vis = runtime.desktop_icons_visible.load(Ordering::Acquire);
    let mut items = build_workspace_menu_items(locale, hotkey_label, auto_hide, desktop_vis);
    let insert_pos = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Action { id, .. } if id == "ws:desktop_icons"))
        .map(|idx| idx + 1)
        .unwrap_or(items.len());
    items.insert(
        insert_pos,
        PopoverMenuItem::action("ws:toggle_lang", language_switch_menu_label(locale)),
    );
    PopoverContent::Menu { title: None, items }
}

pub fn build_dock_app_menu_content(
    app_id: &str,
    locale: UiLocale,
    runtime: &ShellRuntime,
) -> Option<PopoverContent> {
    let entry = runtime.find_dock_entry_by_app_id(app_id)?;

    let is_pinned = runtime
        .pin_store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_pinned(&entry.app_id)
        || entry.is_pinned;

    let s = locale.strings();
    let open_windows_header = match locale {
        UiLocale::ZhCn => "打开窗口",
        UiLocale::EnUs => s.menu_open_windows_header,
    };

    let mut items = Vec::new();
    if !entry.windows.is_empty() {
        items.push(PopoverMenuItem::Header(open_windows_header.into()));
        for w in entry.windows.iter().take(8) {
            let label = truncate_menu_label(&w.title, 34, locale);
            items.push(
                PopoverMenuItem::action(format!("dock:focus:{}", w.hwnd), label)
                    .checked(w.is_active),
            );
        }
        items.push(PopoverMenuItem::Separator);
    }

    if entry.launch_path.is_some() || entry.exe_path.is_some() {
        items.push(PopoverMenuItem::action(
            format!("dock:new_window:{}", entry.app_id),
            s.menu_new_window,
        ));
    }

    if is_pinned {
        items.push(PopoverMenuItem::action(
            format!("dock:unpin:{}", entry.app_id),
            s.menu_remove_from_dock,
        ));
    } else {
        if entry.launch_path.is_some() || entry.exe_path.is_some() {
            items.push(PopoverMenuItem::action(
                format!("dock:pin:{}", entry.app_id),
                s.menu_keep_in_dock,
            ));
        }
        if !entry.is_running && runtime.is_recent_non_running_app(&entry.app_id) {
            items.push(PopoverMenuItem::action(
                format!("dock:remove_recent:{}", entry.app_id),
                s.menu_remove_from_recents,
            ));
        }
    }

    if entry.exe_path.is_some() || entry.launch_path.is_some() {
        items.push(PopoverMenuItem::action(
            format!("dock:reveal:{}", entry.app_id),
            s.menu_show_in_explorer,
        ));
    }

    items.push(PopoverMenuItem::Separator);
    items.push(PopoverMenuItem::action(
        format!("dock:change_icon:{}", entry.app_id),
        s.menu_change_icon,
    ));
    if runtime.has_custom_icon_override(&entry.app_id) {
        items.push(PopoverMenuItem::action(
            format!("dock:reset_icon:{}", entry.app_id),
            s.menu_reset_icon,
        ));
    }

    let hidden_hwnds = hidden_app_hwnds(&entry.app_id);
    let has_hidden = !hidden_hwnds.is_empty();
    let has_visible_unminimized = entry
        .windows
        .iter()
        .any(|w| !w.is_minimized && !is_hwnd_app_hidden(w.hwnd));
    let has_running_windows =
        entry.is_running && (!entry.hwnds.is_empty() || !entry.windows.is_empty() || has_hidden);
    items.push(PopoverMenuItem::Separator);
    if entry.is_running && has_hidden && !has_visible_unminimized {
        items.push(
            PopoverMenuItem::action(format!("dock:unhide:{}", entry.app_id), s.menu_show)
                .enabled(true)
                .alt(format!("dock:hide_others:{}", entry.app_id), s.menu_hide_others),
        );
    } else {
        items.push(
            PopoverMenuItem::action(format!("dock:hide:{}", entry.app_id), s.menu_hide)
                .enabled(entry.is_running && (has_visible_unminimized || !entry.hwnds.is_empty()))
                .alt(format!("dock:hide_others:{}", entry.app_id), s.menu_hide_others),
        );
    }
    items.push(
        PopoverMenuItem::action(
            format!("dock:close_all:{}", entry.app_id),
            s.menu_close_all_windows,
        )
        .enabled(has_running_windows),
    );
    items.push(
        PopoverMenuItem::action(format!("dock:quit:{}", entry.app_id), s.menu_quit)
            .enabled(entry.is_running)
            .alt(format!("dock:force_quit:{}", entry.app_id), s.menu_force_quit)
            .alt_destructive(true),
    );

    Some(PopoverContent::Menu {
        title: Some(truncate_menu_label(&entry.title, 30, locale)),
        items,
    })
}

fn format_relative_time_label(timestamp_unix_secs: u64, now_unix_secs: u64, locale: UiLocale) -> String {
    if timestamp_unix_secs == 0 {
        return String::new();
    }
    let delta = now_unix_secs.saturating_sub(timestamp_unix_secs);
    match locale {
        UiLocale::ZhCn => {
            if delta < 60 {
                "刚刚".to_string()
            } else if delta < 3600 {
                format!("{} 分钟前", delta / 60)
            } else if delta < 86_400 {
                format!("{} 小时前", delta / 3600)
            } else if delta < 86_400 * 30 {
                format!("{} 天前", delta / 86_400)
            } else {
                format!("{} 个月前", (delta / (86_400 * 30)).max(1))
            }
        }
        UiLocale::EnUs => {
            if delta < 60 {
                "Just now".to_string()
            } else if delta < 3600 {
                format!("{}m ago", delta / 60)
            } else if delta < 86_400 {
                format!("{}h ago", delta / 3600)
            } else if delta < 86_400 * 30 {
                format!("{}d ago", delta / 86_400)
            } else {
                format!("{}mo ago", (delta / (86_400 * 30)).max(1))
            }
        }
    }
}

/// Enumerates up to 15 newest visible files/folders inside the configured Downloads Stack folder
/// and builds a [`PopoverContent::DownloadsStack`] payload (safe to call off the UI thread).
pub fn build_downloads_stack_content(
    folder_override: Option<&str>,
    locale: UiLocale,
) -> PopoverContent {
    let s = locale.strings();
    let is_zh = locale == UiLocale::ZhCn;
    let folder_opt = resolve_downloads_folder(folder_override);
    let Some(dir) = folder_opt else {
        return PopoverContent::DownloadsStack {
            folder_title: s.dock_downloads_label.to_string(),
            folder_path: String::new(),
            items: Vec::new(),
            error_or_empty_hint: Some(s.downloads_unreachable.to_string()),
            is_zh,
        };
    };

    let folder_path = dir.to_string_lossy().into_owned();
    let folder_title = if folder_override.is_some_and(|raw| !raw.trim().is_empty()) {
        dir.file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| s.dock_downloads_label.to_string())
    } else {
        s.dock_downloads_label.to_string()
    };

    if !dir.exists() || !dir.is_dir() {
        return PopoverContent::DownloadsStack {
            folder_title,
            folder_path,
            items: Vec::new(),
            error_or_empty_hint: Some(s.downloads_unreachable.to_string()),
            is_zh,
        };
    }

    let now_unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entries = list_recent_folder_items(&dir, DEFAULT_FOLDER_STACK_LIMIT);
    let items: Vec<DownloadsStackItem> = entries
        .into_iter()
        .map(|entry| {
            let rel = format_relative_time_label(entry.timestamp_unix_secs, now_unix_secs, locale);
            DownloadsStackItem::new(
                entry.name,
                entry.path.to_string_lossy().into_owned(),
                entry.is_dir,
                rel,
            )
        })
        .collect();
    let error_or_empty_hint = items.is_empty().then(|| s.downloads_empty.to_string());

    PopoverContent::DownloadsStack {
        folder_title,
        folder_path,
        items,
        error_or_empty_hint,
        is_zh,
    }
}

fn build_downloads_stack_menu_content(locale: UiLocale) -> PopoverContent {
    let (title, items) = build_downloads_stack_menu(locale);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}

fn build_apps_launcher_menu_content(locale: UiLocale) -> PopoverContent {
    let (title, items) = build_apps_launcher_dock_menu(locale);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}

/// Builds the frame-0 [`PopoverContent::WindowFan`] payload for `app_id` (returning `None` if the
/// app does not currently have `>= 2` open windows). Populates cached fallback app icons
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
    if entry.windows.len() < 2 {
        return None;
    }
    let fallback_icon: Option<RgbaImage> = runtime.icon_store.dock_fallback_rgba(&entry.app_id);
    let mut cards = Vec::with_capacity(entry.windows.len().min(WINDOW_FAN_MAX_CARDS));
    let mut targets = Vec::with_capacity(entry.windows.len().min(WINDOW_FAN_MAX_CARDS));
    for w in entry.windows.iter().take(WINDOW_FAN_MAX_CARDS) {
        let title = if w.title.trim().is_empty() {
            entry.title.clone()
        } else {
            w.title.clone()
        };
        cards.push(
            WindowFanCard::new(w.hwnd, title, w.is_active, w.is_minimized)
                .with_app_icon(fallback_icon.clone()),
        );
        targets.push((w.hwnd, w.is_minimized));
    }
    Some((
        PopoverContent::WindowFan {
            app_id: entry.app_id,
            app_name: entry.title,
            windows: cards,
            is_zh: locale == UiLocale::ZhCn,
        },
        targets,
    ))
}

/// Spawns a single bounded background worker that captures downscaled (`<= 220x140 px`) thumbnails
/// for up to [`WINDOW_FAN_MAX_CARDS`] windows (preferring the cached Genie preview snapshot for
/// minimized windows) and hydrates `PopoverState` in place only while `req_id` remains current.
pub fn spawn_window_fan_thumbnail_worker(
    req_id: u64,
    targets: Vec<(isize, bool)>,
    runtime: Arc<ShellRuntime>,
) {
    if targets.is_empty() {
        return;
    }
    crate::os_services::thread_pool::submit_mta(move || {
        let genie_client = runtime.genie_client();
        for (hwnd, is_minimized) in targets.into_iter().take(WINDOW_FAN_MAX_CARDS) {
            if runtime.current_fan_request_id() != req_id {
                return;
            }
            let thumb_raw: Option<(u32, u32, Vec<u8>)> = if is_minimized {
                genie_client
                    .as_ref()
                    .and_then(|client| client.load_preview_snapshot(hwnd))
                    .and_then(|snap| downscale_bgra_to_rgba_thumbnail(&snap, 220, 140))
            } else {
                capture_window_rgba_thumbnail(hwnd, 220, 140)
            };
            if runtime.current_fan_request_id() != req_id {
                return;
            }
            if let Some((w, h, rgba)) = thumb_raw
                && let Some(img) = RgbaImage::new(w, h, rgba)
            {
                let rt_check = Arc::clone(&runtime);
                runtime.popover_handle.update_if(move |state, _| {
                    if rt_check.current_fan_request_id() != req_id {
                        return false;
                    }
                    state.update_window_fan_thumbnail(hwnd, img)
                });
            }
        }
    });
}

fn build_dock_settings_menu_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let items = build_dock_settings_menu_full(
        locale,
        runtime.dock_auto_hide_enabled.load(Ordering::Acquire),
        runtime.show_recents_enabled(),
        runtime.downloads_stack_enabled(),
        runtime.show_apps_launcher_enabled(),
        runtime.separate_spaces_enabled(),
        runtime.icon_tiles_enabled(),
        runtime.dock_icon_size_dip(),
        runtime.dock_magnify_percent(),
    );
    PopoverContent::Menu { title: None, items }
}

fn build_recycle_bin_menu_content(locale: UiLocale, runtime: &ShellRuntime) -> PopoverContent {
    let status = *runtime
        .last_recycle_status
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let (title, items) = build_trash_menu(locale, status.is_empty, status.item_count);
    PopoverContent::Menu {
        title: Some(title),
        items,
    }
}

/// Builds the live [`ControlCenterState`] from shared runtime snapshots.
pub fn build_control_center_state(runtime: &ShellRuntime) -> ControlCenterState {
    let sys = runtime
        .last_system_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let media_legacy = runtime
        .last_media_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let media_live = runtime
        .last_media_playback
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wifi_legacy = runtime
        .last_wifi_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let net = runtime
        .last_network_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let eth = runtime
        .last_ethernet_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wifi_nets_raw = runtime
        .last_wifi_networks
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt = runtime
        .last_bluetooth_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_devices_snap = runtime
        .last_bluetooth_devices
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_nearby_raw = runtime
        .last_bluetooth_nearby
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let bt_connecting_ids = runtime
        .cc_bt_connecting_ids
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let audio_output_devices: Vec<AudioOutputDeviceItem> = runtime
        .last_audio_outputs
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|d| AudioOutputDeviceItem {
            id: d.id.clone(),
            name: d.name.clone(),
            is_default: d.is_default,
        })
        .collect();
    let sound_outputs_expanded = runtime.cc_sound_outputs_expanded.load(Ordering::Acquire);
    let night_light_enabled = *runtime
        .last_night_light
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let energy_saver_enabled = *runtime
        .last_energy_saver
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let brightness_raw = runtime.last_brightness.load(Ordering::Acquire);

    // Strictly decoupled Wired (Ethernet) view items.
    let ethernet_adapters: Vec<EthernetAdapterViewItem> = eth
        .adapters
        .iter()
        .map(|a| EthernetAdapterViewItem {
            interface_index: a.interface_index,
            name: a.display_name.clone(),
            friendly_name: a.friendly_name.clone(),
            connected: a.connected,
            admin_enabled: a.admin_enabled,
            link_speed_bps: a.link_speed_bps,
            speed_compact: a.format_compact_speed().unwrap_or_default(),
            speed_detail: a.format_detail_speed().unwrap_or_default(),
            ipv4_address: a.ipv4_address.clone(),
            gateway_ipv4: a.default_gateway.clone(),
            dns_servers: a.dns_servers.clone(),
            dhcp_enabled: a.dhcp_enabled,
        })
        .collect();
    let ethernet_connected = eth.any_connected;
    let ethernet_admin_enabled = if eth.adapters.is_empty() {
        true
    } else {
        eth.any_admin_enabled
    };
    let ethernet_speed_label = eth
        .primary_speed_bps
        .and_then(crate::os_services::format_link_speed_compact);
    let wired_permission_hint = runtime
        .cc_wired_permission_hint
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    // Strictly decoupled Wireless (WLAN) state — NEVER polluted by Ethernet!
    let wifi_adapter_present = net.has_wifi_adapter || !wifi_nets_raw.is_empty();
    let wifi_connected = wifi_adapter_present && (net.wifi_connected || wifi_legacy.connected);
    let wifi_radio_on = wifi_adapter_present
        && (runtime.last_wifi_radio_on.load(Ordering::Acquire)
            || net.wifi_radio_on
            || wifi_connected);
    let wifi_ssid = if wifi_connected {
        net.ssid
            .filter(|s| !s.is_empty())
            .or_else(|| (!wifi_legacy.ssid.is_empty()).then_some(wifi_legacy.ssid))
    } else {
        None
    };
    let wifi_networks: Vec<WifiNetworkViewItem> = wifi_nets_raw
        .into_iter()
        .map(|n| {
            let signal_bars = match n.signal_quality {
                0..=35 => 1,
                36..=70 => 2,
                _ => 3,
            };
            let (security_tag, cipher_tag) = match n.security {
                Some(crate::os_services::WifiSecurity::Wpa3) => ("WPA3", "AES"),
                Some(crate::os_services::WifiSecurity::Wpa2 { tkip }) => {
                    ("WPA2", if tkip { "TKIP" } else { "AES" })
                }
                Some(crate::os_services::WifiSecurity::Wpa { tkip }) => {
                    ("WPA", if tkip { "TKIP" } else { "AES" })
                }
                Some(crate::os_services::WifiSecurity::Open)
                | Some(crate::os_services::WifiSecurity::Owe) => ("Open", "None"),
                Some(crate::os_services::WifiSecurity::Wep { .. }) => ("WEP", "WEP"),
                None if n.enterprise.is_some() => ("Enterprise", "AES"),
                None => ("WPA2", "AES"),
            };
            WifiNetworkViewItem {
                ssid: n.ssid,
                signal_quality: n.signal_quality,
                signal_bars,
                secured: n.secured,
                security_tag: security_tag.to_string(),
                cipher_tag: cipher_tag.to_string(),
                phy_generation: n.phy_generation,
                connected: n.connected,
                has_profile: n.profile_name.is_some(),
                interface_guid_u128: n.adapter_guid_u128,
            }
        })
        .collect();
    let wifi_scanning = runtime.cc_wifi_scanning.load(Ordering::Acquire);
    let wifi_connecting_ssid = runtime
        .cc_wifi_connecting_ssid
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let wifi_status_error = runtime
        .cc_wifi_status_error
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let is_likely_bt_audio = |name: &str| {
        let lower = name.to_ascii_lowercase();
        lower.contains("airpods")
            || lower.contains("buds")
            || lower.contains("headphone")
            || lower.contains("headset")
            || lower.contains("earbud")
            || lower.contains("speaker")
            || lower.contains("audio")
            || lower.contains("wh-")
            || lower.contains("wf-")
            || lower.contains("bose")
            || lower.contains("beats")
            || lower.contains("jbl")
            || lower.contains("marshall")
            || name.contains("耳机")
            || name.contains("音箱")
    };

    let bluetooth_paired_devices: Vec<BluetoothDeviceViewItem> = bt_devices_snap
        .paired
        .into_iter()
        .map(|d| {
            let is_connecting = bt_connecting_ids.contains(&d.id);
            let is_audio = is_likely_bt_audio(&d.name);
            BluetoothDeviceViewItem {
                id: d.id,
                container_id: d.container_id,
                name: d.name,
                is_paired: true,
                is_connected: d.connected,
                is_audio,
                is_connecting,
                battery_percent: None,
            }
        })
        .collect();
    let bluetooth_nearby_devices: Vec<BluetoothDeviceViewItem> = bt_nearby_raw
        .into_iter()
        .map(|d| {
            let is_connecting = bt_connecting_ids.contains(&d.id);
            let is_audio = is_likely_bt_audio(&d.name);
            BluetoothDeviceViewItem {
                id: d.id,
                container_id: d.container_id,
                name: d.name,
                is_paired: false,
                is_connected: false,
                is_audio,
                is_connecting,
                battery_percent: None,
            }
        })
        .collect();
    let bluetooth_scanning_nearby = runtime.cc_bt_scanning_nearby.load(Ordering::Acquire);
    let bluetooth_status_hint = runtime
        .cc_bt_status_hint
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let network_kind = if wifi_connected {
        match net.link_state {
            crate::os_services::NetworkLinkState::NoInternet(_) => {
                ControlCenterNetworkKind::WifiNoInternet
            }
            _ => ControlCenterNetworkKind::Wifi,
        }
    } else if ethernet_connected {
        ControlCenterNetworkKind::Ethernet
    } else {
        ControlCenterNetworkKind::Offline
    };

    let (media_title, media_artist, media_is_playing, media_can_prev, media_can_next) =
        if media_live.active {
            (
                (!media_live.title.is_empty()).then_some(media_live.title),
                (!media_live.artist.is_empty()).then_some(media_live.artist),
                media_live.is_playing,
                media_live.can_prev,
                media_live.can_next,
            )
        } else if media_legacy.has_session {
            (
                (!media_legacy.title.is_empty()).then_some(media_legacy.title),
                (!media_legacy.artist.is_empty()).then_some(media_legacy.artist),
                media_legacy.is_playing,
                media_legacy.can_prev,
                media_legacy.can_next,
            )
        } else {
            (None, None, false, false, false)
        };

    ControlCenterState {
        volume_percent: sys.volume_percent.unwrap_or(0),
        is_muted: sys.is_muted,
        audio_output_devices,
        sound_outputs_expanded,
        ethernet_adapters,
        ethernet_connected,
        ethernet_admin_enabled,
        ethernet_speed_label,
        ethernet_tun_proxy_active: eth.tun_proxy_active,
        ethernet_tun_proxy_name: eth.tun_proxy_name,
        wired_permission_hint,
        wifi_adapter_present,
        wifi_connected,
        wifi_ssid,
        wifi_radio_on,
        wifi_signal_bars: if wifi_connected { net.signal_bars } else { None },
        wifi_networks,
        wifi_scanning,
        wifi_connecting_ssid,
        wifi_status_error,
        network_is_ethernet: ethernet_connected && !wifi_connected,
        network_kind,
        bluetooth_available: bt.available,
        bluetooth_enabled: bt.available && bt.enabled,
        // Never leak the local radio name ("蓝牙") into subtitle; real connected devices come from
        // `bluetooth_paired_devices`!
        bluetooth_name: None,
        bluetooth_paired_devices,
        bluetooth_nearby_devices,
        bluetooth_scanning_nearby,
        bluetooth_status_hint,
        brightness_percent: (brightness_raw <= 100).then_some(brightness_raw),
        night_light_enabled,
        energy_saver_enabled,
        media_title,
        media_artist,
        media_is_playing,
        media_can_prev,
        media_can_next,
        cpu_percent: sys
            .cpu_usage_percent
            .map(|c| c.clamp(0.0, 100.0).round() as u8)
            .unwrap_or(0),
        memory_percent: sys.memory_load_percent.min(100) as u8,
        dock_auto_hide: runtime.dock_auto_hide_enabled.load(Ordering::Acquire),
        desktop_icons_visible: runtime.desktop_icons_visible.load(Ordering::Acquire),
        reduce_motion: runtime.effective_reduce_motion(),
        do_not_disturb: runtime.is_do_not_disturb(),
        locale: runtime.locale(),
    }
}

/// Builds the initial standalone MenuBar Network Switcher state (`[ Wireless | Wired ]`),
/// selecting `Wired` automatically when Ethernet is connected and Wi-Fi is not, otherwise `Wifi`.
pub fn build_network_menu_state(runtime: &ShellRuntime) -> NetworkMenuState {
    let cc = build_control_center_state(runtime);
    let active_tab = if cc.ethernet_connected && !cc.wifi_connected {
        NetworkMenuTab::Wired
    } else {
        NetworkMenuTab::Wifi
    };
    NetworkMenuState { active_tab, cc }
}

/// Builds the live [`NotificationCenterState`] from shared runtime snapshots, populating
/// per-app grouping metadata, optional attribution (`通过 Microsoft Edge`), cached `48×48` / Dock /
/// Launcher app icons, and currently expanded group keys.
pub fn build_notification_center_state(runtime: &ShellRuntime) -> NotificationCenterState {
    let locale = runtime.locale();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let snap = runtime
        .last_notifications
        .read()
        .unwrap_or_else(|e| e.into_inner());
    let items = snap
        .items
        .iter()
        .map(|n| {
            let group_key = if !n.group_key.trim().is_empty() {
                n.group_key.clone()
            } else {
                n.app_name.trim().to_ascii_lowercase()
            };
            let (icon_key, icon) = if let Some((w, h, ref px)) = n.icon_rgba
                && let Some(img) = RgbaImage::new(w, h, px.clone())
            {
                let key = if !n.icon_key.is_empty() {
                    n.icon_key.clone()
                } else {
                    format!("app:{group_key}")
                };
                (key, Some(img))
            } else if let Some(fallback) = runtime.resolve_notification_fallback_icon(n) {
                (format!("app:{group_key}"), Some(fallback))
            } else {
                (format!("app:{group_key}"), None)
            };
            NotificationItemView {
                id: n.id,
                group_key,
                app_name: n.app_name.clone(),
                attribution: n.attribution.clone(),
                title: n.title.clone(),
                body: n.body.clone(),
                relative_time: locale
                    .format_relative_notification_time(n.timestamp_unix_secs, now_unix),
                icon_key,
                icon,
            }
        })
        .collect();
    NotificationCenterState {
        items,
        expanded_groups: runtime.nc_expanded_groups_snapshot(),
        do_not_disturb: runtime.is_do_not_disturb(),
        locale,
    }
}

/// Builds the localized About This PC summary card payload using cached Win32/Registry/DXGI
/// telemetry (pre-warmed off the UI thread).
pub fn build_about_pc_state(locale: UiLocale, runtime: &ShellRuntime) -> AboutPcState {
    let info = runtime.cached_about_pc_info();
    let ram_summary = info.ram_summary();
    AboutPcState {
        os_name: info.os_name,
        os_build: locale.format_os_build(&info.os_build),
        cpu_name: locale.format_cpu_with_cores(&info.cpu_name, info.logical_cores),
        ram_summary,
        gpu_name: info.gpu_name,
        locale,
    }
}

fn build_menubar_trigger_payload(
    trigger: MenuBarPopoverTrigger,
    runtime: &ShellRuntime,
    hotkey_label: &str,
) -> (PopoverAnchor, PopoverContent) {
    let locale = runtime.locale();
    match trigger {
        MenuBarPopoverTrigger::AppleMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 12.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_apple_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::WindowMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 20.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_window_popover_content(locale, runtime),
        ),
        MenuBarPopoverTrigger::WorkspaceMenu { anchor_x_dip } => (
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: (anchor_x_dip - 24.0).max(6.0),
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            build_workspace_popover_content(locale, hotkey_label, runtime),
        ),
        MenuBarPopoverTrigger::ControlCenter { .. } => {
            // NEVER block the STA UI thread on WinRT `IAsyncOperation`; build immediately from the
            // cached snapshot and wake the background MTA status worker to refresh asynchronously.
            runtime.request_media_refresh();
            let cc = build_control_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::ControlCenter(cc),
            )
        }
        MenuBarPopoverTrigger::Network { anchor_x_dip } => {
            let net_menu = build_network_menu_state(runtime);
            (
                PopoverAnchor::BelowMenuBar {
                    anchor_x_dip: (anchor_x_dip - NETWORK_POPOVER_WIDTH_DIP * 0.5).max(8.0),
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NetworkMenu(net_menu),
            )
        }
        MenuBarPopoverTrigger::Clock { .. } => {
            // Plain Clock click opens Notification Center (Alt+Click toggles DND before reaching here).
            let nc = build_notification_center_state(runtime);
            (
                PopoverAnchor::TopRight {
                    margin_right_dip: 8.0,
                    menubar_height_dip: MENUBAR_HEIGHT_DIP,
                },
                PopoverContent::NotificationCenter(nc),
            )
        }
    }
}

/// Opens or toggles the MenuBar popover corresponding to `trigger` on the primary display.
#[allow(dead_code)]
pub fn handle_menubar_trigger(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    handle_menubar_trigger_on_monitor(trigger, None, runtime, popovers, spotlight);
}

/// Triggers non-blocking background probes on the OS MTA thread pool whenever Control Center
/// opens on `target_hmon`: audio output endpoints, Night Light + Energy Saver status, and
/// monitor-targeted display brightness (`\\.\LCD` -> WMI -> `dxva2.dll` DDC/CI).
fn kickoff_control_center_async_probes(
    target_hmon: isize,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_headless {
        return;
    }
    if let Some(hub) = runtime.os_services_hub() {
        hub.refresh_audio_outputs_async();
        hub.refresh_night_light_and_power_mode_async();
    }
    let rt_br = Arc::clone(runtime);
    let pop_br = Arc::clone(popovers);
    crate::os_services::display_brightness::probe_display_brightness_async(
        target_hmon,
        move |snap| {
            // Only apply if Control Center is still targeting this monitor (or not superseded).
            let current_hmon = rt_br.control_center_active_hmonitor();
            if current_hmon != 0 && target_hmon != 0 && current_hmon != target_hmon {
                return;
            }
            let encoded = snap.map(|s| s.percent.min(100)).unwrap_or(u8::MAX);
            let prev = rt_br.last_brightness.swap(encoded, Ordering::AcqRel);
            if prev != encoded && rt_br.is_control_center_open() {
                let rt_ui = Arc::clone(&rt_br);
                let pop_ui = Arc::clone(&pop_br);
                rt_br.popover_handle.update(move |state, _| {
                    if let Ok(mut ctrl) = pop_ui.try_lock() {
                        ctrl.refresh_open_control_center_in_place_with_state(
                            Some(state),
                            &rt_ui,
                            &pop_ui,
                        );
                    } else {
                        let next_cc = build_control_center_state(&rt_ui);
                        state.update_control_center(next_cc);
                    }
                });
            }
        },
    );
}

/// Triggers a non-blocking single-flight Notification Center refresh on MTA and warms any missing
/// Start Menu / Desktop app icons off the UI thread whenever the Clock popover opens or switches
/// into view.
fn kickoff_notification_center_async_refresh(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_headless {
        return;
    }
    if let Some(hub) = runtime.os_services_hub() {
        hub.refresh_notifications_async();
    }
    let rt_warm = Arc::clone(runtime);
    let pop_warm = Arc::clone(popovers);
    runtime.warm_missing_notification_icons_async(move || {
        if rt_warm.is_notification_center_open() {
            let rt_ui = Arc::clone(&rt_warm);
            let pop_ui = Arc::clone(&pop_warm);
            rt_warm.popover_handle.update(move |state, _| {
                if let Ok(mut ctrl) = pop_ui.try_lock() {
                    ctrl.refresh_open_notification_center_in_place_with_state(
                        Some(state),
                        &rt_ui,
                        &pop_ui,
                    );
                } else {
                    let next_nc = build_notification_center_state(&rt_ui);
                    state.update_notification_center(next_nc);
                }
            });
        }
    });
}

/// Triggers non-blocking background Ethernet + WLAN scan refreshes on MTA whenever the standalone
/// MenuBar Network Switcher opens or switches into view.
fn kickoff_network_menu_async_refresh(runtime: &Arc<ShellRuntime>) {
    if runtime.is_headless {
        return;
    }
    let Some(hub) = runtime.os_services_hub() else {
        return;
    };
    hub.refresh_ethernet_async();
    let wifi_scan_ready = {
        let net = runtime
            .last_network_status
            .read()
            .unwrap_or_else(|e| e.into_inner());
        net.has_wifi_adapter
            && (net.wifi_radio_on
                || net.wifi_connected
                || runtime.last_wifi_radio_on.load(Ordering::Acquire))
    };
    if wifi_scan_ready {
        runtime.cc_wifi_scanning.store(true, Ordering::Release);
        let next_cc = build_control_center_state(runtime);
        runtime.popover_handle.update(move |state, _| {
            state.update_network_menu(next_cc);
        });
        hub.open_wifi_sheet_scan_async();
    }
}

/// Monitor-aware variant of [`handle_menubar_trigger`] anchoring MenuBar popovers on a specific display.
pub fn handle_menubar_trigger_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarTrigger);
    let kind = trigger.kind();
    if matches!(trigger, MenuBarPopoverTrigger::Clock { .. })
        && (runtime.is_option_alt_held() || is_alt_key_down())
    {
        let _ = runtime.toggle_do_not_disturb();
        if runtime.is_notification_center_open()
            && let Ok(mut ctrl) = popovers.lock()
        {
            ctrl.refresh_open_notification_center_in_place(runtime, popovers);
        }
        return;
    }
    // Ensure Spotlight closes (lock-free) if a MenuBar menu is opened.
    let spotlight_open = spotlight.lock().is_ok_and(|sp| sp.is_open());
    if spotlight_open {
        SpotlightController::close_arc(spotlight, runtime);
    }

    let cc_target_hmon = if kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    if kind == MenuBarTriggerKind::Clock && !runtime.is_notification_center_open() {
        runtime.clear_notification_expanded_groups();
    }

    log_info(format!("menubar trigger kind={kind:?} trigger={trigger:?}"));
    let hotkey_label = popovers
        .lock()
        .map(|p| p.launcher_hotkey_label().to_string())
        .unwrap_or_else(|_| "Alt+Space".to_string());
    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);

    let active_after = if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::MenuBar(kind),
            anchor,
            monitor_ctx,
            content,
            runtime,
            popovers,
        );
        ctrl.active_menubar_trigger()
    } else {
        None
    };
    if active_after == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if active_after == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if active_after == Some(MenuBarTriggerKind::Clock) {
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}

/// Switches an already-open MenuBar popover to `trigger` (`SwitchMenu` from press-drag-release or
/// Hover-to-Switch) without closing on matching triggers.
#[allow(dead_code)]
pub fn switch_menubar_menu_in_place(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`switch_menubar_menu_in_place`].
pub fn switch_menubar_menu_in_place_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, monitor_ctx, runtime, popovers);
}

/// macOS MenuBar Hover-to-Switch: while ANY MenuBar menu or Control Center is already open,
/// horizontally hovering another MenuBar trigger seamlessly switches & repositions `PopoverWindow`
/// in-place without requiring a click.
#[allow(dead_code)]
pub fn handle_menubar_hover_switch(
    trigger: MenuBarPopoverTrigger,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    handle_menubar_hover_switch_on_monitor(trigger, None, runtime, popovers);
}

/// Monitor-aware variant of [`handle_menubar_hover_switch`].
pub fn handle_menubar_hover_switch_on_monitor(
    trigger: MenuBarPopoverTrigger,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let _stage = enter_ui_stage(UiStage::MenuBarHoverSwitch);
    let target_kind = trigger.kind();
    let hotkey_label = {
        let Ok(ctrl) = popovers.lock() else {
            return;
        };
        let Some(active_kind) = ctrl.active_menubar_trigger() else {
            return;
        };
        if active_kind == target_kind {
            return;
        }
        ctrl.launcher_hotkey_label().to_string()
    };

    let cc_target_hmon = if target_kind == MenuBarTriggerKind::ControlCenter {
        let hmon = monitor_ctx
            .map(|c| c.monitor_id)
            .filter(|&id| id != 0)
            .unwrap_or_else(|| runtime.primary_monitor_id());
        runtime.set_control_center_active_hmonitor(hmon);
        runtime.set_sound_outputs_expanded(false);
        Some(hmon)
    } else {
        None
    };

    let (anchor, content) = build_menubar_trigger_payload(trigger, runtime, &hotkey_label);
    let switched_kind = if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_menubar_trigger().is_some()
        && ctrl.active_menubar_trigger() != Some(target_kind)
    {
        ctrl.last_hover_switch_at = Some(Instant::now());
        ctrl.show_content_on_monitor(
            ActivePopoverSource::MenuBar(target_kind),
            anchor,
            monitor_ctx,
            content,
            false,
            true,
            runtime,
            popovers,
        );
        Some(target_kind)
    } else {
        None
    };
    if switched_kind == Some(MenuBarTriggerKind::ControlCenter)
        && let Some(hmon) = cc_target_hmon
    {
        kickoff_control_center_async_probes(hmon, runtime, popovers);
    } else if switched_kind == Some(MenuBarTriggerKind::Network) {
        kickoff_network_menu_async_refresh(runtime);
    } else if switched_kind == Some(MenuBarTriggerKind::Clock) {
        runtime.clear_notification_expanded_groups();
        kickoff_notification_center_async_refresh(runtime, popovers);
    }
}

/// Returns `true` if `cursor_px` lies within the MenuBar tray icon hit-box centered at
/// `anchor_x_dip` (plus `1.0 DIP` tolerance).
pub(crate) fn cursor_within_tray_icon(
    cursor_px: (i32, i32),
    menubar_pos_px: (i32, i32),
    scale: f32,
    anchor_x_dip: f32,
) -> bool {
    let eff_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let local_x = (cursor_px.0 - menubar_pos_px.0) as f32 / eff_scale;
    let local_y = (cursor_px.1 - menubar_pos_px.1) as f32 / eff_scale;
    (local_x - anchor_x_dip).abs() <= MENUBAR_TRAY_ITEM_W_DIP * 0.5 + 1.0
        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
}

/// Shows a lightweight floating tooltip bubble below a MenuBar system tray icon when no menu
/// or Control Center popover is currently open.
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    show_tray_tooltip_bubble_on_monitor(tray_id, tooltip, anchor_x_dip, None, runtime, popovers);
}

/// Monitor-aware variant of [`show_tray_tooltip_bubble`].
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble_on_monitor(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            tray_id.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Dismisses any visible tray tooltip bubble without disturbing open menus or Control Center.
pub fn hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_only(runtime);
    }
}

/// Immediately hard-hides any visible tray tooltip bubble in `0 ms` (`hide_overlay_window` +
/// `PopoverState::hard_hide`) without disturbing open menus, Control Center, or Spotlight.
pub fn hard_hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_hard(runtime);
    }
}

/// Shows the MenuBar external network icon's frosted hover focus-tooltip bubble directly below
/// `menubar-network` when no MenuBar popover or menu is currently open.
pub fn show_menubar_network_hover_tooltip_on_monitor(
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_menubar_popover_open() {
        return;
    }
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            MENUBAR_NETWORK_TOOLTIP_ID.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Hard-hides the MenuBar external network icon's hover focus-tooltip without disturbing open
/// Network Switcher popovers, Control Center, menus, or third-party tray tooltips.
pub fn hide_menubar_network_hover_tooltip(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_network_tooltip_hard(runtime);
    }
}

/// Opens the non-activating hover-dwell [`PopoverContent::WindowFan`] flyout above a multi-window
/// Dock icon on `monitor_ctx`. Returns `true` if the flyout was shown, or `false` if suppressed
/// (non-fan popover already open, `< 2` windows, or virtual `rune:apps` icon).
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

/// Executes selection of a [`WindowFanCard`] (`hwnd`, `is_minimized`): restores minimized windows
/// via the Genie actor (falling back to `restore_or_reopen_hwnd`) or raises visible windows via
/// `focus_specific_hwnd` without affecting sibling minimized windows.
pub fn handle_window_fan_select_action(hwnd: isize, is_minimized: bool, runtime: &Arc<ShellRuntime>) {
    if hwnd == 0 {
        return;
    }
    let actually_minimized = is_minimized || unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool();
    let relaunch_path = runtime.relaunch_path_for_app(None, hwnd);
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

/// Opens a localized right-click context menu above a Dock application icon on the active Dock.
/// `anchor_x_dip` is Dock-window-local and translated to monitor-relative DIPs via `dock_offset_x_dip`.
pub fn open_dock_app_context_menu(
    app_id: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctx = PopoverMonitorContext::active_dock(runtime);
    open_dock_app_context_menu_on_monitor(app_id, anchor_x_dip, ctx, runtime, popovers);
}

/// Monitor-aware variant of [`open_dock_app_context_menu`] supporting both the primary Dock and
/// multi-monitor secondary Docks (and routing virtual `rune:apps` to its compact 2-item menu).
pub fn open_dock_app_context_menu_on_monitor(
    app_id: &str,
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let locale = runtime.locale();
    let (source, content) = if is_virtual_apps_launcher_id(app_id) {
        (
            ActivePopoverSource::DockAppsLauncherMenu,
            build_apps_launcher_menu_content(locale),
        )
    } else {
        let Some(content) = build_dock_app_menu_content(app_id, locale, runtime) else {
            return;
        };
        (ActivePopoverSource::DockApp(app_id.to_string()), content)
    };
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };

    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            source,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the frosted-glass Downloads Stack popover above the primary Dock Downloads icon.
/// Directory enumeration executes on a short background worker thread so slow/network paths never
/// stall the UI event loop.
pub fn open_downloads_stack_popover(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_popover_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_popover`].
pub fn open_downloads_stack_popover_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    if let Ok(mut ctrl) = popovers.lock()
        && ctrl.active_source == Some(ActivePopoverSource::DockDownloadsStack)
    {
        ctrl.close(runtime);
        return;
    }

    let locale = runtime.locale();
    let folder_override = runtime.downloads_folder_override();
    let rt_bg = Arc::clone(runtime);
    let pop_bg = Arc::clone(popovers);
    crate::os_services::thread_pool::submit_mta(move || {
        let content = build_downloads_stack_content(folder_override.as_deref(), locale);
        let rt_ui = Arc::clone(&rt_bg);
        let pop_ui = Arc::clone(&pop_bg);
        rt_bg.menubar_handle.update(move |_, _| {
            let anchor = PopoverAnchor::AboveDock {
                anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
                dock_top_y_dip: monitor_ctx.dock_top_y_dip,
            };
            if let Ok(mut ctrl) = pop_ui.lock() {
                ctrl.open_or_toggle_on_monitor(
                    ActivePopoverSource::DockDownloadsStack,
                    anchor,
                    Some(monitor_ctx),
                    content,
                    &rt_ui,
                    &pop_ui,
                );
            }
        });
        rt_bg.wake_menubar_surface();
    });
}

/// Opens the localized right-click context menu above the primary Dock Downloads Stack icon.
pub fn open_downloads_stack_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_downloads_stack_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_downloads_stack_context_menu`].
pub fn open_downloads_stack_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_downloads_stack_menu_content(runtime.locale());
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockDownloadsStackMenu,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized Dock blank-area settings context menu (`Auto-Hide`, `Show Recent Apps`,
/// `Downloads Stack`, `Show Apps Icon`, `Dock Follows Active Display`, `Squircle Icon Tiles`,
/// `Dock Size`, `Magnification`) on the active Dock.
pub fn open_dock_settings_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_dock_settings_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_dock_settings_menu`].
pub fn open_dock_settings_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_dock_settings_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockSettings,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Opens the localized right-click context menu above the active Dock Recycle Bin icon.
pub fn open_recycle_bin_context_menu(
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    open_recycle_bin_context_menu_on_monitor(
        anchor_x_dip,
        PopoverMonitorContext::active_dock(runtime),
        runtime,
        popovers,
    );
}

/// Monitor-aware variant of [`open_recycle_bin_context_menu`].
pub fn open_recycle_bin_context_menu_on_monitor(
    anchor_x_dip: f32,
    monitor_ctx: PopoverMonitorContext,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    runtime.dismiss_window_fan_visit();
    let content = build_recycle_bin_menu_content(runtime.locale(), runtime);
    let anchor = PopoverAnchor::AboveDock {
        anchor_x_dip: monitor_ctx.dock_layout.dock_offset_x_dip() + anchor_x_dip,
        dock_top_y_dip: monitor_ctx.dock_top_y_dip,
    };
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.open_or_toggle_on_monitor(
            ActivePopoverSource::DockRecycleBin,
            anchor,
            Some(monitor_ctx),
            content,
            runtime,
            popovers,
        );
    }
}

/// Builds the full [`PopoverCallbacks`] wired to all MenuBar menus, Dock context menus,
/// Recycle Bin actions, Control Center controls, and one-click `中文 | EN` language switching.
pub fn build_popover_callbacks(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> PopoverCallbacks {
    // 1. Unified menu item dispatch
    let rt_menu = Arc::clone(&runtime);
    let pop_menu = Arc::clone(&popovers);
    let sp_menu = Arc::clone(&spotlight);
    let on_menu_action = Arc::new(move |action_id: &str| {
        if action_id == "apple:about" {
            if let Ok(mut ctrl) = pop_menu.lock() {
                ctrl.switch_to_about_pc(&rt_menu, &pop_menu);
            }
            return;
        }

        // Capture monitor context before closing so monitor-aware actions (e.g. "apps:open",
        // "ws:spotlight") open on the triggering display.
        let (trigger_monitor, trigger_monitor_id) = pop_menu
            .lock()
            .ok()
            .map(|ctrl| (ctrl.active_monitor_metrics(), ctrl.active_monitor_id()))
            .unwrap_or((None, None));

        // Dismiss popover cleanly before executing the selected menu action.
        if let Ok(mut ctrl) = pop_menu.lock() {
            ctrl.close(&rt_menu);
        }

        dispatch_menu_action(
            action_id,
            trigger_monitor,
            trigger_monitor_id,
            &rt_menu,
            &pop_menu,
            &sp_menu,
        );
    });

    // 2. Control Center volume slider (routes non-blocking through persistent `AUDIO_ACTOR` + 300ms override)
    let rt_vol = Arc::clone(&runtime);
    let on_volume_change = Arc::new(move |vol: u8| {
        let scalar = (vol.min(100) as f32) / 100.0;
        rt_vol.apply_user_volume_input(scalar, true);
    });

    // 2b. Control Center Display brightness slider (routes non-blocking via `\\.\LCD` IOCTL actor)
    let rt_bright = Arc::clone(&runtime);
    let on_brightness_change = Arc::new(move |pct: u8| {
        rt_bright.apply_user_brightness_input(pct);
    });

    // 3. Control Center mute toggle (non-blocking `AUDIO_ACTOR` + 300ms override)
    let rt_mute = Arc::clone(&runtime);
    let on_toggle_mute = Arc::new(move || {
        let _ = rt_mute.apply_user_mute_toggle();
    });

    // 3b. Control Center Sound output device floating sheet refresh + `IPolicyConfig` select
    let rt_out_tog = Arc::clone(&runtime);
    let on_toggle_sound_outputs = Arc::new(move || {
        if !rt_out_tog.is_headless
            && let Some(hub) = rt_out_tog.os_services_hub()
        {
            hub.refresh_audio_outputs_async();
        }
    });

    let rt_out_sel = Arc::clone(&runtime);
    let on_select_audio_output = Arc::new(move |device_id: &str| {
        rt_out_sel.select_audio_output_device(device_id.to_string());
    });

    // 4. Control Center WinRT GSMTC media buttons (event-driven via `OsServicesHub`, 0 polling)
    let rt_prev = Arc::clone(&runtime);
    let on_media_prev = Arc::new(move || rt_prev.media_skip_previous());

    let rt_pp = Arc::clone(&runtime);
    let on_media_play_pause = Arc::new(move || rt_pp.media_toggle_play_pause());

    let rt_next = Arc::clone(&runtime);
    let on_media_next = Arc::new(move || rt_next.media_skip_next());

    // 5. Control Center Dock Auto-Hide toggle (persisted to settings.json)
    let rt_auto = Arc::clone(&runtime);
    let on_toggle_autohide = Arc::new(move || {
        let _ = rt_auto.toggle_dock_auto_hide();
        let next_cc = build_control_center_state(&rt_auto);
        rt_auto.popover_handle.update(move |state, _| {
            state.update_control_center(next_cc);
        });
    });

    // 6. Control Center Desktop Icons toggle (`0ms` optimistic UI + MTA reconciliation)
    let rt_desk = Arc::clone(&runtime);
    let on_toggle_desktop_icons = Arc::new(move || {
        let current = rt_desk.desktop_icons_visible.load(Ordering::Acquire);
        let target = !current;
        rt_desk.desktop_icons_visible.store(target, Ordering::Release);
        let optimistic_cc = build_control_center_state(&rt_desk);
        rt_desk.popover_handle.update(move |state, _| {
            state.update_control_center(optimistic_cc);
        });
        let rt = Arc::clone(&rt_desk);
        crate::os_services::thread_pool::submit_mta(move || match set_desktop_icons_visible(target) {
            Ok(now_visible) => {
                rt.desktop_icons_visible
                    .store(now_visible, Ordering::Release);
                let next_cc = build_control_center_state(&rt);
                rt.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc);
                });
            }
            Err(err) => {
                eprintln!("[shell-app] set_desktop_icons_visible failed: {err}");
                rt.desktop_icons_visible.store(current, Ordering::Release);
                let revert_cc = build_control_center_state(&rt);
                rt.popover_handle.update(move |state, _| {
                    state.update_control_center(revert_cc);
                });
            }
        });
    });

    // 7. Control Center Independent Wired / Wi-Fi / Bluetooth toggles & Floating Sheet callbacks.
    // Primary Bento view NEVER opens `ms-settings:`; settings URIs live strictly on sheet footers!
    let rt_wired_tog = Arc::clone(&runtime);
    let on_toggle_wired = Arc::new(move |if_index: u32, enable: bool| {
        let rt = Arc::clone(&rt_wired_tog);
        if let Some(hub) = rt.os_services_hub() {
            let rt_done = Arc::clone(&rt);
            hub.set_ethernet_adapter_enabled_async(if_index, enable, move |res| match res {
                crate::os_services::EthernetToggleResult::Success(snap) => {
                    {
                        let mut guard = rt_done
                            .last_ethernet_status
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        *guard = snap;
                    }
                    rt_done.sync_menubar_network_icon();
                    *rt_done
                        .cc_wired_permission_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    let next_cc = build_control_center_state(&rt_done);
                    rt_done.popover_handle.update(move |state, _| {
                        state.update_control_center(next_cc.clone());
                        state.update_network_menu(next_cc);
                    });
                }
                crate::os_services::EthernetToggleResult::PermissionDenied
                | crate::os_services::EthernetToggleResult::Failed(_) => {
                    let hint = rt_done.locale().strings().cc_wired_admin_hint.to_string();
                    *rt_done
                        .cc_wired_permission_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(hint);
                    let next_cc = build_control_center_state(&rt_done);
                    rt_done.popover_handle.update(move |state, tx| {
                        if matches!(state.content, PopoverContent::NetworkMenu(_)) {
                            state.update_network_menu(next_cc);
                            state.switch_cc_network_sheet(ControlCenterSheetKind::Wired);
                        } else {
                            state.update_control_center(next_cc);
                            state.open_cc_floating_sheet(ControlCenterSheetKind::Wired, Some(tx));
                        }
                    });
                }
            });
        }
    });

    let on_copy_ip = Arc::new(move |ip: &str| {
        if let Err(err) = copy_text_to_clipboard(ip) {
            eprintln!("[shell-app] copy_text_to_clipboard failed: {err}");
        }
    });

    let rt_wifi_tog = Arc::clone(&runtime);
    let on_toggle_wifi = Arc::new(move || {
        let next = !rt_wifi_tog.last_wifi_radio_on.load(Ordering::Acquire);
        rt_wifi_tog.set_wifi_radio_enabled(next);
    });

    let rt_bt_tog = Arc::clone(&runtime);
    let on_toggle_bluetooth = Arc::new(move || {
        let next = {
            let bt = rt_bt_tog
                .last_bluetooth_status
                .read()
                .unwrap_or_else(|e| e.into_inner());
            !bt.enabled
        };
        rt_bt_tog.set_bluetooth_radio_enabled(next);
    });

    let rt_sheet = Arc::clone(&runtime);
    let pop_sheet = Arc::clone(&popovers);
    let on_cc_sheet_changed = Arc::new(move |sheet: Option<ControlCenterSheetKind>| {
        if let Some(next_tab) = match sheet {
            Some(ControlCenterSheetKind::Wifi) => Some(NetworkMenuTab::Wifi),
            Some(ControlCenterSheetKind::Wired) => Some(NetworkMenuTab::Wired),
            _ => None,
        } && let Ok(mut ctrl) = pop_sheet.try_lock()
            && let Some(PopoverContent::NetworkMenu(ref mut nm)) = ctrl.active_content
        {
            nm.active_tab = next_tab;
        }
        let Some(hub) = rt_sheet.os_services_hub() else {
            return;
        };
        match sheet {
            Some(ControlCenterSheetKind::Wired) => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.cc_bt_scanning_nearby.store(false, Ordering::Release);
                hub.refresh_ethernet_async();
            }
            Some(ControlCenterSheetKind::Wifi) => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.cc_bt_scanning_nearby.store(false, Ordering::Release);
                rt_sheet.cc_wifi_scanning.store(true, Ordering::Release);
                let next_cc = build_control_center_state(&rt_sheet);
                rt_sheet.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc.clone());
                    state.update_network_menu(next_cc);
                });
                hub.open_wifi_sheet_scan_async();
            }
            Some(ControlCenterSheetKind::Bluetooth) => {
                rt_sheet.cc_bt_scanning_nearby.store(true, Ordering::Release);
                let next_cc = build_control_center_state(&rt_sheet);
                rt_sheet.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc);
                });
                hub.refresh_bluetooth_devices_async();
                hub.start_bluetooth_nearby_scan();
            }
            Some(ControlCenterSheetKind::Sound) | None => {
                hub.stop_bluetooth_nearby_scan();
                rt_sheet.clear_cc_transient_sheet_state();
            }
        }
    });

    let rt_wifi_saved = Arc::clone(&runtime);
    let on_wifi_connect_saved = Arc::new(move |ssid: &str, guid: u128| {
        *rt_wifi_saved
            .cc_wifi_connecting_ssid
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(ssid.to_string());
        *rt_wifi_saved
            .cc_wifi_status_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(hub) = rt_wifi_saved.os_services_hub() {
            let rt_done = Arc::clone(&rt_wifi_saved);
            let adapter_guid = (guid != 0).then_some(guid);
            hub.connect_wifi_saved_async(ssid.to_string(), adapter_guid, move |res| {
                *rt_done
                    .cc_wifi_connecting_ssid
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                if let Err(err) = res {
                    *rt_done
                        .cc_wifi_status_error
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(err);
                }
                let next_cc = build_control_center_state(&rt_done);
                rt_done.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc.clone());
                    state.update_network_menu(next_cc);
                });
            });
        }
    });

    let rt_wifi_pw = Arc::clone(&runtime);
    let on_wifi_connect_password = Arc::new(
        move |ssid: &str, pw_bytes: &[u8], sec_tag: &str, cipher_tag: &str, guid: u128| {
            *rt_wifi_pw
                .cc_wifi_connecting_ssid
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(ssid.to_string());
            *rt_wifi_pw
                .cc_wifi_status_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            let tkip = cipher_tag.eq_ignore_ascii_case("TKIP");
            let security = match sec_tag {
                "WPA3" => crate::os_services::WifiSecurity::Wpa3,
                "WPA" => crate::os_services::WifiSecurity::Wpa { tkip },
                "Open" => crate::os_services::WifiSecurity::Open,
                "WEP" => crate::os_services::WifiSecurity::Wep { shared: false },
                _ => crate::os_services::WifiSecurity::Wpa2 { tkip },
            };
            let raw_ssid = rt_wifi_pw
                .last_wifi_networks
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|n| n.ssid == ssid)
                .map(|n| n.raw_ssid.clone())
                .unwrap_or_else(|| ssid.as_bytes().to_vec());
            let mut key_bytes = pw_bytes.to_vec();
            if let Some(hub) = rt_wifi_pw.os_services_hub() {
                let rt_done = Arc::clone(&rt_wifi_pw);
                let adapter_guid = (guid != 0).then_some(guid);
                hub.connect_wifi_personal_async(
                    ssid.to_string(),
                    raw_ssid,
                    security,
                    key_bytes,
                    adapter_guid,
                    move |res| {
                        *rt_done
                            .cc_wifi_connecting_ssid
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        if let Err(err) = res {
                            *rt_done
                                .cc_wifi_status_error
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = Some(err);
                        }
                        let next_cc = build_control_center_state(&rt_done);
                        rt_done.popover_handle.update(move |state, _| {
                            state.update_control_center(next_cc.clone());
                            state.update_network_menu(next_cc);
                        });
                    },
                );
            } else {
                key_bytes.fill(0);
            }
        },
    );

    let rt_wifi_disc = Arc::clone(&runtime);
    let on_wifi_disconnect = Arc::new(move || {
        if let Some(hub) = rt_wifi_disc.os_services_hub() {
            hub.disconnect_wifi_async();
        }
    });

    let pop_pw_focus = Arc::clone(&popovers);
    let on_wifi_password_focus_changed = Arc::new(move |wants_focus: bool| {
        if let Ok(ctrl) = pop_pw_focus.lock() {
            ctrl.set_keyboard_focusable(wants_focus);
        }
    });

    let rt_bt_dev = Arc::clone(&runtime);
    let on_bt_toggle_device = Arc::new(
        move |device_id: &str, container_id: Option<&str>, currently_connected: bool| {
            rt_bt_dev
                .cc_bt_connecting_ids
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.to_string());
            if let Some(hub) = rt_bt_dev.os_services_hub() {
                let rt_done = Arc::clone(&rt_bt_dev);
                let id_done = device_id.to_string();
                let target_connect = !currently_connected;
                hub.toggle_bluetooth_audio_async(
                    device_id.to_string(),
                    container_id.map(str::to_string),
                    target_connect,
                    move |res| {
                        rt_done
                            .cc_bt_connecting_ids
                            .write()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id_done);
                        if let Err(err) = res {
                            *rt_done
                                .cc_bt_status_hint
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = Some(err);
                        } else {
                            *rt_done
                                .cc_bt_status_hint
                                .write()
                                .unwrap_or_else(|e| e.into_inner()) = None;
                        }
                        if let Some(h) = rt_done.os_services_hub() {
                            h.refresh_bluetooth_devices_async();
                        }
                        let next_cc = build_control_center_state(&rt_done);
                        rt_done.popover_handle.update(move |state, _| {
                            state.update_control_center(next_cc);
                        });
                    },
                );
            }
        },
    );

    let rt_bt_pair = Arc::clone(&runtime);
    let on_bt_pair_device = Arc::new(move |device_id: &str| {
        rt_bt_pair
            .cc_bt_connecting_ids
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_string());
        if let Some(hub) = rt_bt_pair.os_services_hub() {
            let rt_done = Arc::clone(&rt_bt_pair);
            let id_done = device_id.to_string();
            hub.pair_bluetooth_device_async(device_id.to_string(), None, move |outcome| {
                rt_done
                    .cc_bt_connecting_ids
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id_done);
                if !outcome.paired && !outcome.message.trim().is_empty() {
                    *rt_done
                        .cc_bt_status_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(outcome.message);
                } else {
                    *rt_done
                        .cc_bt_status_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                }
                let next_cc = build_control_center_state(&rt_done);
                rt_done.popover_handle.update(move |state, _| {
                    state.update_control_center(next_cc);
                });
            });
        }
    });

    // Floating-sheet bottom footer ONLY settings launchers:
    let make_settings_opener = |uri: &'static str| {
        let rt_s = Arc::clone(&runtime);
        let pop_s = Arc::clone(&popovers);
        Arc::new(move || {
            if let Ok(mut ctrl) = pop_s.lock() {
                ctrl.close(&rt_s);
            }
            thread::spawn(move || {
                if let Err(err) = open_settings_uri(uri) {
                    eprintln!("[shell-app] open {uri} failed: {err}");
                }
            });
        })
    };
    let on_open_ethernet_settings = make_settings_opener("ms-settings:network-ethernet");
    let on_open_wifi_settings = make_settings_opener("ms-settings:network-wifi");
    let on_open_bluetooth_settings = make_settings_opener("ms-settings:bluetooth");
    let on_open_sound_settings = make_settings_opener("ms-settings:sound");

    // 8. One-click `中文 | EN` segmented switch in Control Center
    let rt_lang = Arc::clone(&runtime);
    let pop_lang = Arc::clone(&popovers);
    let sp_lang = Arc::clone(&spotlight);
    let on_set_locale = Arc::new(move |next_locale: UiLocale| {
        if rt_lang.locale() != next_locale {
            apply_locale_everywhere(next_locale, &rt_lang, &pop_lang, &sp_lang);
        }
    });

    // 8b. Control Center Reduce Motion Bento toggle
    let rt_rm = Arc::clone(&runtime);
    let on_toggle_reduce_motion = Arc::new(move || {
        let _ = rt_rm.toggle_reduce_motion_override();
        let next_cc = build_control_center_state(&rt_rm);
        rt_rm.popover_handle.update(move |state, _| {
            state.update_control_center(next_cc);
        });
    });

    // 8c. Control Center / Notification Center Do Not Disturb toggle
    let rt_dnd = Arc::clone(&runtime);
    let on_toggle_do_not_disturb = Arc::new(move || {
        let _ = rt_dnd.toggle_do_not_disturb();
        let next_cc = build_control_center_state(&rt_dnd);
        let next_nc = build_notification_center_state(&rt_dnd);
        rt_dnd.popover_handle.update(move |state, _| {
            state.update_control_center(next_cc);
            state.update_notification_center(next_nc);
        });
    });

    // 8d. Control Center Night Light (CloudStore) & Energy Saver (`powrprof.dll` overlay) toggles
    let rt_nl = Arc::clone(&runtime);
    let on_toggle_night_light = Arc::new(move || {
        rt_nl.toggle_night_light();
    });

    let rt_es = Arc::clone(&runtime);
    let on_toggle_energy_saver = Arc::new(move || {
        rt_es.toggle_energy_saver();
    });

    // 8e. Notification Center activate, single-dismiss, group-dismiss, group-toggle, clear-all,
    // and system notification settings
    let rt_nc_activate = Arc::clone(&runtime);
    let pop_nc_activate = Arc::clone(&popovers);
    let on_activate_notification = Arc::new(move |id: u32| {
        if let Ok(mut ctrl) = pop_nc_activate.lock() {
            ctrl.close(&rt_nc_activate);
        }
        rt_nc_activate.activate_notification(id);
    });

    let rt_nc_dismiss = Arc::clone(&runtime);
    let pop_nc_dismiss = Arc::clone(&popovers);
    let on_dismiss_notification = Arc::new(move |id: u32| {
        rt_nc_dismiss.dismiss_notification(id);
        if let Ok(mut ctrl) = pop_nc_dismiss.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_dismiss, &pop_nc_dismiss);
        }
    });

    let rt_nc_dismiss_group = Arc::clone(&runtime);
    let pop_nc_dismiss_group = Arc::clone(&popovers);
    let on_dismiss_notification_group = Arc::new(move |group_key: &str| {
        rt_nc_dismiss_group.dismiss_notification_group(group_key);
        if let Ok(mut ctrl) = pop_nc_dismiss_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_dismiss_group,
                &pop_nc_dismiss_group,
            );
        }
    });

    let rt_nc_toggle_group = Arc::clone(&runtime);
    let pop_nc_toggle_group = Arc::clone(&popovers);
    let on_toggle_notification_group = Arc::new(move |group_key: &str| {
        rt_nc_toggle_group.toggle_notification_group_expanded(group_key);
        if let Ok(mut ctrl) = pop_nc_toggle_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_toggle_group,
                &pop_nc_toggle_group,
            );
        }
    });

    let rt_nc_clear = Arc::clone(&runtime);
    let pop_nc_clear = Arc::clone(&popovers);
    let on_clear_all_notifications = Arc::new(move || {
        rt_nc_clear.clear_all_notifications();
        if let Ok(mut ctrl) = pop_nc_clear.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_clear, &pop_nc_clear);
        }
    });

    let rt_nc_settings = Arc::clone(&runtime);
    let pop_nc_settings = Arc::clone(&popovers);
    let on_open_notification_settings = Arc::new(move || {
        if let Ok(mut ctrl) = pop_nc_settings.lock() {
            ctrl.close(&rt_nc_settings);
        }
        thread::spawn(|| {
            if let Err(err) = open_settings_uri("ms-settings:notifications") {
                eprintln!("[shell-app] open Notification settings failed: {err}");
            }
        });
    });

    // 9. Dismiss callback (Escape / Done inside Rune view)
    let rt_dismiss = Arc::clone(&runtime);
    let pop_dismiss = Arc::clone(&popovers);
    let on_dismiss = Arc::new(move || {
        if let Ok(mut ctrl) = pop_dismiss.lock() {
            ctrl.close(&rt_dismiss);
        }
    });

    PopoverCallbacks {
        on_menu_action: Some(on_menu_action),
        on_volume_change: Some(on_volume_change),
        on_brightness_change: Some(on_brightness_change),
        on_toggle_mute: Some(on_toggle_mute),
        on_toggle_sound_outputs: Some(on_toggle_sound_outputs),
        on_select_audio_output: Some(on_select_audio_output),
        on_media_prev: Some(on_media_prev),
        on_media_play_pause: Some(on_media_play_pause),
        on_media_next: Some(on_media_next),
        on_toggle_autohide: Some(on_toggle_autohide),
        on_toggle_desktop_icons: Some(on_toggle_desktop_icons),
        on_toggle_reduce_motion: Some(on_toggle_reduce_motion),
        on_toggle_do_not_disturb: Some(on_toggle_do_not_disturb),
        on_toggle_night_light: Some(on_toggle_night_light),
        on_toggle_energy_saver: Some(on_toggle_energy_saver),
        on_toggle_wired: Some(on_toggle_wired),
        on_copy_ip: Some(on_copy_ip),
        on_toggle_wifi: Some(on_toggle_wifi),
        on_toggle_bluetooth: Some(on_toggle_bluetooth),
        on_open_bluetooth: None,
        on_open_network: None,
        on_cc_sheet_changed: Some(on_cc_sheet_changed),
        on_wifi_connect_saved: Some(on_wifi_connect_saved),
        on_wifi_connect_password: Some(on_wifi_connect_password),
        on_wifi_disconnect: Some(on_wifi_disconnect),
        on_wifi_password_focus_changed: Some(on_wifi_password_focus_changed),
        on_bt_toggle_device: Some(on_bt_toggle_device),
        on_bt_pair_device: Some(on_bt_pair_device),
        on_open_ethernet_settings: Some(on_open_ethernet_settings),
        on_open_wifi_settings: Some(on_open_wifi_settings),
        on_open_bluetooth_settings: Some(on_open_bluetooth_settings),
        on_open_sound_settings: Some(on_open_sound_settings),
        on_activate_notification: Some(on_activate_notification),
        on_dismiss_notification: Some(on_dismiss_notification),
        on_dismiss_notification_group: Some(on_dismiss_notification_group),
        on_toggle_notification_group: Some(on_toggle_notification_group),
        on_clear_all_notifications: Some(on_clear_all_notifications),
        on_open_notification_settings: Some(on_open_notification_settings),
        on_set_locale: Some(on_set_locale),
        on_dismiss: Some(on_dismiss),
    }
}

fn query_dwm_frame_insets(hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut win = RECT::default();
    let mut ext = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut win).is_err() {
            return (0, 0, 0, 0);
        }
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        );
        if hr.is_err() {
            return (0, 0, 0, 0);
        }
    }
    (
        (ext.left - win.left).max(0),
        (ext.top - win.top).max(0),
        (win.right - ext.right).max(0),
        (win.bottom - ext.bottom).max(0),
    )
}

fn set_window_rect_px(hwnd: HWND, rect: RECT) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Animates `target_hwnd` cleanly into one of the macOS 3-state usable-desktop window placements
/// (`Fill`, `LeftHalf`, `RightHalf`, `Center75Percent`) using `MotionConfig` timing (`0ms` snap
/// under `Reduce Motion`).
pub fn animate_window_placement(
    target_hwnd: isize,
    placement: DesktopWindowPlacement,
    runtime: &Arc<ShellRuntime>,
) {
    if target_hwnd == 0 || runtime.is_own_hwnd(target_hwnd) {
        return;
    }
    let cfg = runtime.current_motion_config();
    let reduce_motion =
        runtime.effective_reduce_motion() || runtime.are_window_animations_disabled();
    let dock_auto_hide = runtime.dock_auto_hide_enabled.load(Ordering::Acquire);
    let dock_pill_height_dip = runtime.current_dock_pill_height_dip();
    let active_dock_hmon = runtime.active_dock_monitor();
    crate::os_services::thread_pool::submit_mta(move || {
        let hwnd = HWND(target_hwnd as *mut std::ffi::c_void);
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return;
        }
        if unsafe { IsIconic(hwnd) }.as_bool() {
            let _suppress = reduce_motion.then(MinAnimateSuppressor::suppress);
            let _ = restore_or_reopen_hwnd(target_hwnd, None);
        } else if unsafe { IsZoomed(hwnd) }.as_bool() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
        }
        let mut from_rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut from_rect) }.is_err() {
            return;
        }
        let insets = query_dwm_frame_insets(hwnd);
        let metrics = query_monitor_metrics_for_hwnd(target_hwnd);
        let scale = f64::from(metrics.scale);
        let menubar_h = menubar_height_px_for_scale(scale);
        let dock_reserve = dock_resting_reserve_px_for_pill_height(dock_pill_height_dip, scale);
        let usable = query_usable_desktop_rect_for_hwnd_on_active_dock(
            target_hwnd,
            active_dock_hmon,
            menubar_h,
            dock_reserve,
            dock_auto_hide,
        );
        let to_rect = compute_usable_desktop_window_rect(usable, placement, insets);
        let duration_ms = compute_window_resize_duration_ms_from_rects(
            from_rect,
            to_rect,
            metrics.dpi,
            cfg.official.window_resize_sec_per_150px,
            cfg.official.window_resize_min_ms,
            cfg.official.window_resize_max_ms,
            reduce_motion,
        );
        if duration_ms == 0 {
            set_window_rect_px(hwnd, to_rect);
            return;
        }
        let start = Instant::now();
        let animator = WindowResizeAnimator::new(from_rect, to_rect, duration_ms, 0);
        loop {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            let (step_rect, done) = animator.sample(elapsed_ms);
            set_window_rect_px(hwnd, step_rect);
            if done {
                break;
            }
            thread::sleep(Duration::from_millis(8));
        }
    });
}

fn dispatch_menu_action(
    action_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    trigger_monitor_id: Option<isize>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    if let Some(shell_action) =
        ShellAction::from_menu_action_id(action_id, runtime.is_option_alt_held())
    {
        match shell_action {
            ShellAction::OpenSystemInfo => {
                thread::spawn(|| {
                    if let Err(err) = open_system_information() {
                        eprintln!("[shell-app] open_system_information failed: {err}");
                    }
                });
                return;
            }
            ShellAction::LockScreen { .. } => {
                crate::os_services::thread_pool::submit_mta(|| {
                    if let Err(err) = lock_workstation() {
                        eprintln!("[shell-app] lock_workstation failed: {err}");
                    }
                });
                return;
            }
            ShellAction::Sleep { .. } => {
                crate::os_services::thread_pool::submit_mta(|| {
                    if let Err(err) = sleep_system() {
                        eprintln!("[shell-app] sleep_system failed: {err}");
                    }
                });
                return;
            }
            ShellAction::CloseAllWindows { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    crate::os_services::thread_pool::submit_mta(move || {
                        if let Err(err) = close_all_windows_for_app_hwnd(hwnd) {
                            eprintln!("[shell-app] close_all_windows_for_app_hwnd failed: {err}");
                        }
                    });
                }
                return;
            }
            ShellAction::MinimizeAllWindows { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    let animations_disabled = runtime.are_window_animations_disabled();
                    crate::os_services::thread_pool::submit_mta(move || {
                        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                        if let Err(err) = minimize_all_windows_for_app_hwnd(hwnd) {
                            eprintln!(
                                "[shell-app] minimize_all_windows_for_app_hwnd failed: {err}"
                            );
                        }
                    });
                }
                return;
            }
            ShellAction::ForceQuitApp { app_id: None } => {
                if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                    crate::os_services::thread_pool::submit_mta(move || {
                        if let Err(err) = force_quit_app_by_hwnd(hwnd) {
                            eprintln!("[shell-app] force_quit_app_by_hwnd failed: {err}");
                        }
                    });
                }
                return;
            }
            ShellAction::ToggleDoNotDisturb => {
                let _ = runtime.toggle_do_not_disturb();
                return;
            }
            ShellAction::ToggleReduceMotion => {
                let _ = runtime.toggle_reduce_motion_override();
                return;
            }
            ShellAction::HideOtherApps {
                target_app_id: Some(ref app_id),
            } => {
                let target_id = app_id.clone();
                if let Some((_, mut input)) =
                    runtime.build_dock_click_input(&target_id, DockModifiers::default())
                {
                    input.modifiers = DockModifiers {
                        alt: true,
                        ctrl: true,
                        win: false,
                        shift: false,
                    };
                    let rt_hide = Arc::clone(runtime);
                    thread::spawn(move || {
                        let mut ops = Win32WindowActionOps;
                        if let Err(err) = execute_dock_click(&mut ops, &input) {
                            log_warn(format!(
                                "[shell-app] hide_others via execute_dock_click failed: {err}"
                            ));
                            eprintln!("[shell-app] hide_others via execute_dock_click failed: {err}");
                        }
                        rt_hide.request_tracker_refresh(false);
                    });
                }
                return;
            }
            _ => {}
        }
    }

    match action_id {
        // Apple Menu & Workspace system actions
        "apple:settings" | "ws:settings" => {
            thread::spawn(|| {
                if let Err(err) = open_system_settings() {
                    eprintln!("[shell-app] open_system_settings failed: {err}");
                }
            });
        }
        "apple:taskmgr" | "ws:taskmgr" => {
            thread::spawn(|| {
                if let Err(err) = open_task_manager() {
                    eprintln!("[shell-app] open_task_manager failed: {err}");
                }
            });
        }
        "apple:lock" => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = lock_workstation() {
                    eprintln!("[shell-app] lock_workstation failed: {err}");
                }
            });
        }
        "apple:sleep" => {
            crate::os_services::thread_pool::submit_mta(|| {
                if let Err(err) = sleep_system() {
                    eprintln!("[shell-app] sleep_system failed: {err}");
                }
            });
        }
        "apple:autohide" | "ws:autohide" => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        "apple:toggle_lang" | "ws:toggle_lang" => {
            let next = runtime.locale().toggle();
            apply_locale_everywhere(next, runtime, popovers, spotlight);
        }
        "apple:quit" => {
            runtime.quit_shell();
        }
        "ws:spotlight" => {
            let _ = SpotlightController::open_on_monitor(
                spotlight,
                trigger_monitor_id,
                runtime,
                popovers,
            );
        }
        "ws:desktop_icons" => {
            let target = !runtime.desktop_icons_visible.load(Ordering::Acquire);
            let rt = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || match set_desktop_icons_visible(target) {
                Ok(vis) => rt.desktop_icons_visible.store(vis, Ordering::Release),
                Err(err) => eprintln!("[shell-app] set_desktop_icons_visible failed: {err}"),
            });
        }

        // MenuBar Window actions (applied ONLY when an external manageable window is foreground)
        "win:tile_left" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::LeftHalf, runtime);
            }
        }
        "win:tile_right" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::RightHalf, runtime);
            }
        }
        "win:center_75" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::Center75Percent, runtime);
            }
        }
        "win:maximize" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                animate_window_placement(hwnd, DesktopWindowPlacement::Fill, runtime);
            }
        }
        "win:minimize" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                let animations_disabled = runtime.are_window_animations_disabled();
                if !animations_disabled && let Some(client) = runtime.genie_client() {
                    let icon_rect = runtime.dock_slot_screen_rect_px(None, hwnd);
                    let dock_hwnd = runtime.dock_hwnd();
                    let duration_ms = runtime.current_motion_config().measured.minimize_genie_ms;
                    crate::os_services::thread_pool::submit_mta(move || {
                        if client.are_animations_disabled() {
                            let _suppress = MinAnimateSuppressor::suppress();
                            if let Err(err) = minimize_window(hwnd) {
                                eprintln!("[shell-app] minimize_window failed: {err}");
                            }
                            return;
                        }
                        let snap = capture_window_bgra(hwnd);
                        client.minimize_explicit(
                            hwnd,
                            vec![hwnd],
                            snap,
                            icon_rect,
                            dock_hwnd,
                            duration_ms,
                            false,
                        );
                    });
                } else {
                    crate::os_services::thread_pool::submit_mta(move || {
                        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                        if let Err(err) = minimize_window(hwnd) {
                            eprintln!("[shell-app] minimize_window failed: {err}");
                        }
                    });
                }
            }
        }
        "win:topmost" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = toggle_window_topmost(hwnd) {
                        eprintln!("[shell-app] toggle_window_topmost failed: {err}");
                    }
                });
            }
        }
        "win:close" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = close_window(hwnd) {
                        eprintln!("[shell-app] close_window failed: {err}");
                    }
                });
            }
        }
        "win:force_quit" => {
            if let Some(hwnd) = runtime.active_foreground_target_hwnd() {
                crate::os_services::thread_pool::submit_mta(move || {
                    if let Err(err) = force_quit_window_process(hwnd) {
                        eprintln!("[shell-app] force_quit_window_process failed: {err}");
                    }
                });
            }
        }

        // Recycle Bin & Downloads Stack actions
        "trash:open" => {
            thread::spawn(|| {
                if let Err(err) = open_recycle_bin() {
                    eprintln!("[shell-app] open_recycle_bin failed: {err}");
                }
            });
        }
        "trash:empty" => {
            let rt = Arc::clone(runtime);
            thread::spawn(move || {
                if let Err(err) = empty_recycle_bin() {
                    eprintln!("[shell-app] empty_recycle_bin failed: {err}");
                }
                rt.refresh_recycle_bin_with_followup();
            });
        }
        "downloads:open" => {
            let folder_override = runtime.downloads_folder_override();
            thread::spawn(move || {
                if let Some(dir) = resolve_downloads_folder(folder_override.as_deref())
                    && let Err(err) = open_path_safely(&dir)
                {
                    eprintln!("[shell-app] open Downloads folder failed: {err}");
                }
            });
        }
        "downloads:remove" => {
            runtime.set_downloads_stack_enabled(false);
        }
        "apps:open" => {
            runtime.toggle_apps_launcher(trigger_monitor);
        }
        "apps:remove" => {
            runtime.set_show_apps_launcher(false);
        }
        "dock_cfg:autohide" => {
            let _ = runtime.toggle_dock_auto_hide();
        }
        "dock_cfg:show_recents" => {
            runtime.set_show_recents(!runtime.show_recents_enabled());
        }
        "dock_cfg:downloads_stack" => {
            runtime.set_downloads_stack_enabled(!runtime.downloads_stack_enabled());
        }
        "dock_cfg:show_apps_launcher" => {
            runtime.set_show_apps_launcher(!runtime.show_apps_launcher_enabled());
        }
        "dock_cfg:separate_spaces" | "dock_cfg:secondary_docks" => {
            runtime.set_separate_spaces_enabled(!runtime.separate_spaces_enabled());
        }
        "dock_cfg:icon_tiles" => {
            runtime.set_icon_tiles_enabled(!runtime.icon_tiles_enabled());
        }

        // Dock, Downloads Stack Popover, Window Fan, & Tray fallback Context Menu dynamic actions
        _ => {
            if let Some(fan_action) = parse_window_fan_action(action_id) {
                handle_window_fan_select_action(fan_action.hwnd, fan_action.is_minimized, runtime);
                return;
            }
            if let Some(stack_action) = parse_downloads_stack_action(action_id) {
                match stack_action {
                    DownloadsStackAction::OpenItem(path)
                    | DownloadsStackAction::OpenFolder(path) => {
                        if !path.trim().is_empty() {
                            thread::spawn(move || {
                                if let Err(err) = open_path_safely(Path::new(&path)) {
                                    eprintln!("[shell-app] open_path_safely failed: {err}");
                                }
                            });
                        }
                    }
                }
                return;
            }
            if let Some(sz_str) = action_id.strip_prefix("dock_cfg:size:") {
                if let Ok(sz) = sz_str.parse::<u32>() {
                    runtime.set_dock_icon_size_dip(sz);
                }
                return;
            }
            if let Some(mag_str) = action_id.strip_prefix("dock_cfg:magnify:") {
                if let Ok(pct) = mag_str.parse::<u32>() {
                    runtime.set_dock_magnify_percent(pct);
                }
                return;
            }
            dispatch_dock_context_action(action_id, runtime);
        }
    }
}

fn dispatch_dock_context_action(action_id: &str, runtime: &Arc<ShellRuntime>) {
    if let Some(hwnd_str) = action_id.strip_prefix("dock:focus:") {
        if let Ok(hwnd) = hwnd_str.parse::<isize>() {
            let is_minimized = unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool();
            let relaunch_path = runtime.relaunch_path_for_app(None, hwnd);
            let animations_disabled = runtime.are_window_animations_disabled();
            if is_minimized && !animations_disabled && let Some(client) = runtime.genie_client() {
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
                if is_minimized {
                    let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                    if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                        eprintln!("[shell-app] restore_or_reopen_hwnd failed: {err}");
                    }
                } else if let Err(err) = focus_specific_hwnd(hwnd) {
                    eprintln!("[shell-app] focus_specific_hwnd failed: {err}");
                }
            });
        }
        return;
    }

    let lookup_entry =
        |app_id: &str| -> Option<DockAppEntry> { runtime.find_dock_entry_by_app_id(app_id) };

    if let Some(app_id) = action_id.strip_prefix("dock:new_window:") {
        if let Some(entry) = lookup_entry(app_id) {
            if let Some(aumid) =
                crate::state::resolve_uwp_aumid(None, entry.launch_path.as_deref())
            {
                let aumid_log = aumid.clone();
                crate::os_services::activate_application_async(
                    aumid,
                    Some(Box::new(move |res| {
                        if let Err(err) = res {
                            eprintln!(
                                "[shell-app] Dock new_window activate_application('{aumid_log}') failed: {err}"
                            );
                        }
                    })),
                );
            } else {
                thread::spawn(move || {
                    if let Err(err) = launch_new_window(&entry) {
                        eprintln!("[shell-app] launch_new_window failed: {err}");
                    }
                });
            }
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:pin:") {
        if let Some(entry) = lookup_entry(app_id)
            && let Some(launch_path) = entry.launch_path.clone().or(entry.exe_path.clone())
        {
            let shortcut = PinnedShortcut {
                app_id: entry.app_id.clone(),
                title: entry.title.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path,
                profile_directory: None,
            };
            if let Ok(mut store) = runtime.pin_store.lock()
                && let Err(err) = store.pin_app(shortcut)
            {
                eprintln!("[shell-app] PinStore::pin_app failed: {err}");
            }
            runtime.prune_recents_matching_pins();
            runtime.request_tracker_refresh(true);
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:remove_recent:") {
        runtime.remove_recent_app(app_id);
    } else if let Some(app_id) = action_id.strip_prefix("dock:change_icon:") {
        let app_id_owned = app_id.to_string();
        let rt_pick = Arc::clone(runtime);
        let _ = thread::Builder::new()
            .name("shell-app-icon-picker".into())
            .spawn(move || {
                if let Some(chosen) = pick_icon_file(0) {
                    rt_pick.apply_custom_icon_override(&app_id_owned, chosen);
                }
            });
    } else if let Some(app_id) = action_id.strip_prefix("dock:reset_icon:") {
        runtime.reset_custom_icon_override(app_id);
    } else if let Some(app_id) = action_id.strip_prefix("dock:unpin:") {
        if let Ok(mut store) = runtime.pin_store.lock()
            && let Err(err) = store.unpin_app(app_id)
        {
            eprintln!("[shell-app] PinStore::unpin_app failed: {err}");
        }
        runtime.request_tracker_refresh(true);
    } else if let Some(app_id) = action_id.strip_prefix("dock:reveal:") {
        if let Some(entry) = lookup_entry(app_id)
            && let Some(path) = entry.exe_path.or(entry.launch_path)
        {
            thread::spawn(move || {
                if let Err(err) = reveal_in_explorer(&path) {
                    eprintln!("[shell-app] reveal_in_explorer failed: {err}");
                }
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:unhide:") {
        if let Some(entry) = lookup_entry(app_id) {
            let hidden = hidden_app_hwnds(&entry.app_id);
            let rt_unhide = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                let mut ops = Win32WindowActionOps;
                if let Err(err) = ops.unhide_windows(&hidden) {
                    log_warn(format!("[shell-app] unhide_windows failed: {err}"));
                    eprintln!("[shell-app] unhide_windows failed: {err}");
                } else if let Some(&top_hwnd) = hidden.first() {
                    let _ = focus_specific_hwnd(top_hwnd);
                }
                rt_unhide.request_tracker_refresh(false);
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:hide:") {
        if let Some(entry) = lookup_entry(app_id) {
            let mut target_hwnds = Vec::with_capacity(entry.windows.len() + entry.hwnds.len());
            for w in &entry.windows {
                if w.hwnd != 0
                    && !w.is_minimized
                    && !is_hwnd_app_hidden(w.hwnd)
                    && !target_hwnds.contains(&w.hwnd)
                {
                    target_hwnds.push(w.hwnd);
                }
            }
            for &raw in &entry.hwnds {
                if raw != 0 && !is_hwnd_app_hidden(raw) && !target_hwnds.contains(&raw) {
                    let h = HWND(raw as *mut _);
                    if unsafe { IsWindow(Some(h)) }.as_bool()
                        && !unsafe { IsIconic(h) }.as_bool()
                    {
                        target_hwnds.push(raw);
                    }
                }
            }
            if target_hwnds.is_empty() {
                for &raw in &entry.hwnds {
                    if raw != 0 && !is_hwnd_app_hidden(raw) && !target_hwnds.contains(&raw) {
                        target_hwnds.push(raw);
                    }
                }
            }
            runtime.set_last_dock_activated_app(None);
            runtime.mark_dock_app_inactive(&entry.app_id);
            let app_key = entry.app_id;
            let rt_hide = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                let mut ops = Win32WindowActionOps;
                if let Err(err) = ops.hide_app_windows(&app_key, &target_hwnds) {
                    log_warn(format!(
                        "[shell-app] hide_app_windows('{app_key}') failed: {err}"
                    ));
                    eprintln!("[shell-app] hide_app_windows('{app_key}') failed: {err}");
                }
                rt_hide.request_tracker_refresh(false);
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:close_all:") {
        if let Some(entry) = lookup_entry(app_id) {
            let rt_close = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                if let Err(err) = close_all_windows(&entry) {
                    log_warn(format!(
                        "[shell-app] close_all_windows('{}') failed: {err}",
                        entry.title
                    ));
                    eprintln!("[shell-app] close_all_windows failed: {err}");
                }
                rt_close.request_tracker_refresh(false);
                thread::sleep(Duration::from_millis(250));
                rt_close.request_tracker_refresh(false);
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:quit:") {
        if let Some(entry) = lookup_entry(app_id) {
            runtime.set_last_dock_activated_app(None);
            runtime.mark_dock_app_inactive(&entry.app_id);
            let rt_quit = Arc::clone(runtime);
            crate::os_services::thread_pool::submit_mta(move || {
                if let Err(err) = quit_app(&entry) {
                    log_warn(format!(
                        "[shell-app] quit_app('{}') failed: {err}",
                        entry.title
                    ));
                    eprintln!("[shell-app] dock quit_app failed: {err}");
                }
                rt_quit.request_tracker_refresh(false);
                thread::sleep(Duration::from_millis(250));
                rt_quit.request_tracker_refresh(false);
            });
        }
    } else if let Some(app_id) = action_id.strip_prefix("dock:force_quit:")
        && let Some(entry) = lookup_entry(app_id)
    {
        runtime.set_last_dock_activated_app(None);
        runtime.mark_dock_app_inactive(&entry.app_id);
        let rt_fq = Arc::clone(runtime);
        crate::os_services::thread_pool::submit_mta(move || {
            if let Err(err) = force_quit_app(&entry) {
                log_warn(format!(
                    "[shell-app] force_quit_app('{}') failed: {err}",
                    entry.title
                ));
                eprintln!("[shell-app] force_quit_app failed: {err}");
            }
            rt_fq.request_tracker_refresh(false);
            thread::sleep(Duration::from_millis(250));
            rt_fq.request_tracker_refresh(false);
        });
    }
}

/// Non-activating, click-through Tahoe Mini Volume HUD window controller backed by a dedicated
/// windowless `PopoverState` surface so it never steals focus or collides with open menus.
pub struct VolumeHudController {
    hud_handle: rune::AppHandle<shell_ui::PopoverState>,
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    backdrop: Option<HostBackdropController>,
    visible: bool,
    visible_atomic: Arc<AtomicBool>,
    fading: bool,
    pending_show: bool,
    release_on_close: bool,
    last_level: u8,
    last_muted: bool,
}

impl VolumeHudController {
    pub fn new(hud_handle: rune::AppHandle<shell_ui::PopoverState>, release_on_close: bool) -> Self {
        Self {
            hud_handle,
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            backdrop: None,
            visible: false,
            visible_atomic: Arc::new(AtomicBool::new(false)),
            fading: false,
            pending_show: false,
            release_on_close,
            last_level: 0,
            last_muted: false,
        }
    }

    #[allow(dead_code)]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn visible_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.visible_atomic)
    }

    fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        self.visible_atomic.store(visible, Ordering::Release);
    }

    pub fn attach_hwnd(&mut self, handle: &WindowHandle, hwnd: isize, runtime: &ShellRuntime) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        runtime.set_volume_hud_hwnd(hwnd);
        if let Err(err) = configure_hud_overlay_window(hwnd) {
            eprintln!("[shell-app] VolumeHud configure_hud_overlay_window failed: {err}");
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd);
        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover()) {
            Ok(mut controller) => {
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] VolumeHud HostBackdropController failed: {err}"),
        }
        if self.pending_show && !runtime.is_control_center_open() {
            self.pending_show = false;
            self.present_live(runtime.effective_reduce_transparency());
        } else {
            self.pending_show = false;
            self.set_visible(false);
            let _ = hide_volume_hud_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                self.hud_handle.hide();
            }
        }
    }

    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let old_hwnd = self.hwnd;
        self.backdrop = None;
        self.hwnd = 0;
        self.window_handle = None;
        self.set_visible(false);
        runtime.set_volume_hud_hwnd(0);
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
    }

    pub fn show(&mut self, level: u8, muted: bool, runtime: &ShellRuntime, now_ms: u64) {
        // Mutual exclusion: never reveal the mini Volume HUD while Control Center is open.
        if runtime.is_control_center_open() {
            self.hide();
            return;
        }
        let was_visible = self.visible;
        self.set_visible(true);
        self.fading = false;
        self.last_level = level.min(100);
        self.last_muted = muted;
        let locale = runtime.locale();
        let cfg = runtime.current_motion_config();
        let rm = runtime.effective_reduce_motion();
        let rt_flag = runtime.effective_reduce_transparency();

        runtime.broadcast_to_all_menubars(move |mb| {
            mb.show_volume_hud(level, muted, now_ms);
        });
        let content = PopoverContent::VolumeHud {
            level: level.min(100),
            muted,
            locale,
        };
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        self.hud_handle.update(move |state, _| {
            state.set_locale(locale);
            state.set_shadow_margin_dip(shadow_margin);
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
            if was_visible {
                state.switch_content(content);
            } else {
                state.open(content);
            }
        });

        if self.hwnd == 0 {
            if !self.release_on_close {
                return;
            }
            let est_scale = (runtime.current_layout().scale as f32).max(0.5);
            let monitor = get_primary_monitor_bounds_px();
            let rect_px = compute_volume_hud_rect_px(
                VOLUME_HUD_MARGIN_RIGHT_DIP,
                MENUBAR_HEIGHT_DIP,
                (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                monitor,
                est_scale,
            );
            let (outer_px, _) = expand_card_rect_with_shadow_margin_px(
                rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                est_scale,
            );
            self.pending_show = true;
            self.hud_handle.set_position((outer_px.left, outer_px.top));
            self.hud_handle.show();
            return;
        }
        self.hud_handle.show();
        self.present_live(rt_flag);
    }

    /// Immediately clears & hides the Volume HUD (no 250ms translucent empty-glass fade-out).
    #[allow(dead_code)]
    pub fn begin_fade_out(&mut self) {
        self.hide();
    }

    pub fn hide(&mut self) {
        if !self.visible && !self.pending_show {
            return;
        }
        self.set_visible(false);
        self.fading = false;
        self.pending_show = false;
        if self.hwnd != 0 {
            let _ = hide_volume_hud_window(self.hwnd, self.backdrop.as_mut());
        }
        self.hud_handle.update(|state, _| {
            state.close();
        });
        if self.release_on_close {
            self.hud_handle.hide();
        }
    }

    fn present_live(&mut self, reduce_transparency: bool) {
        if self.hwnd == 0 {
            return;
        }
        self.dpi_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
        let monitor = get_primary_monitor_bounds_px();
        let rect_px = compute_volume_hud_rect_px(
            VOLUME_HUD_MARGIN_RIGHT_DIP,
            MENUBAR_HEIGHT_DIP,
            (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
            monitor,
            self.dpi_scale,
        );
        let _ = sync_window_click_through_ex_style(self.hwnd, true);
        if self.release_on_close {
            let (outer_px, inner_card_client) = expand_card_rect_with_shadow_margin_px(
                rect_px,
                POPOVER_SHADOW_MARGIN_DIP,
                self.dpi_scale,
            );
            let outer_w_dip = (outer_px.width() as f32) / self.dpi_scale;
            let outer_h_dip = (outer_px.height() as f32) / self.dpi_scale;
            let card_offset_dip = (
                (inner_card_client.left as f32) / self.dpi_scale,
                (inner_card_client.top as f32) / self.dpi_scale,
            );
            if let Some(wh) = &self.window_handle {
                wh.resize_instant((outer_w_dip, outer_h_dip));
                wh.set_position((outer_px.left, outer_px.top));
            }
            let mut hidden_backdrop = None;
            let active_backdrop = if reduce_transparency {
                if let Some(bd) = self.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                &mut hidden_backdrop
            } else {
                &mut self.backdrop
            };
            if let Err(err) = show_volume_hud_window_with_margin(
                self.hwnd,
                active_backdrop,
                outer_px,
                card_offset_dip,
                (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
                VOLUME_HUD_CORNER_RADIUS_DIP,
                self.dpi_scale,
            ) {
                eprintln!("[shell-app] show_volume_hud_window_with_margin failed: {err}");
            }
        } else {
            if let Some(wh) = &self.window_handle {
                wh.resize_instant((VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP));
                wh.set_position((rect_px.left, rect_px.top));
            }
            let backdrop = if reduce_transparency {
                if let Some(bd) = self.backdrop.as_mut() {
                    let _ = bd.hide();
                }
                None
            } else {
                self.backdrop.as_mut()
            };
            if let Err(err) = show_volume_hud_window(
                self.hwnd,
                rect_px,
                VOLUME_HUD_CORNER_RADIUS_DIP,
                self.dpi_scale,
                backdrop,
            ) {
                eprintln!("[shell-app] show_volume_hud_window failed: {err}");
            }
        }
    }
}

fn truncate_menu_label(text: &str, max_chars: usize, locale: UiLocale) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return match locale {
            UiLocale::ZhCn => "未命名窗口".to_string(),
            UiLocale::EnUs => "Untitled Window".to_string(),
        };
    }
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else {
        let kept: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

#[cfg(test)]
mod tests {
    use shell_win32::HOVER_SWITCH_CLICK_GRACE_MS;

    use crate::layout::compute_shell_layout;

    use super::*;

    #[test]
    fn toggle_transition_matches_active_trigger_and_switches_cleanly() {
        let apple = ActivePopoverSource::MenuBar(MenuBarTriggerKind::AppleMenu);
        let window = ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu);
        let dock_edge = ActivePopoverSource::DockApp("edge".to_string());

        assert_eq!(
            decide_toggle_transition(None, &apple, None),
            PopoverToggleDecision::Open
        );
        assert_eq!(
            decide_toggle_transition(Some(&apple), &apple, None),
            PopoverToggleDecision::ToggleOff
        );
        assert_eq!(
            decide_toggle_transition(Some(&apple), &window, None),
            PopoverToggleDecision::Open
        );
        // Clicking a trigger immediately after Hover-to-Switch (including Rune's synthetic
        // pointer_move -> pointer_down on click) keeps the switched menu open instead of
        // immediately toggling it closed.
        assert_eq!(
            decide_toggle_transition(Some(&apple), &apple, Some(0)),
            PopoverToggleDecision::KeepOpenAfterHoverSwitch
        );
        assert_eq!(
            decide_toggle_transition(Some(&apple), &apple, Some(HOVER_SWITCH_CLICK_GRACE_MS)),
            PopoverToggleDecision::KeepOpenAfterHoverSwitch
        );
        assert_eq!(
            decide_toggle_transition(
                Some(&apple),
                &apple,
                Some(HOVER_SWITCH_CLICK_GRACE_MS + 1)
            ),
            PopoverToggleDecision::ToggleOff
        );
        assert_eq!(
            decide_toggle_transition(Some(&dock_edge), &dock_edge, None),
            PopoverToggleDecision::ToggleOff
        );
        assert!(dock_edge.is_dock_popover());
        assert!(ActivePopoverSource::DockRecycleBin.is_dock_popover());
        assert!(!apple.is_dock_popover());
    }

    #[test]
    fn dismiss_target_derives_tight_trigger_rects_for_menubar_and_dock() {
        let layout = compute_shell_layout((0, 0), (1920, 1080), 1.5);
        let pop_rect = RectPx::new(100, 42, 360, 320);

        let mb_target = build_popover_dismiss_target(
            0,
            pop_rect,
            &ActivePopoverSource::MenuBar(MenuBarTriggerKind::WindowMenu),
            PopoverAnchor::BelowMenuBar {
                anchor_x_dip: 140.0,
                menubar_height_dip: MENUBAR_HEIGHT_DIP,
            },
            0,
            0,
            layout,
            1.5,
        );
        let (resolved_pop, resolved_triggers) = mb_target.resolve_physical_rects();
        assert_eq!(resolved_pop, pop_rect);
        assert_eq!(resolved_triggers.len(), 1);
        // Must NOT blanket the entire 1920px MenuBar width — strictly bounded to the trigger!
        assert!(resolved_triggers[0].width() < 200);

        let dock_target = build_popover_dismiss_target(
            0,
            RectPx::new(600, 700, 860, 940),
            &ActivePopoverSource::DockApp("terminal".to_string()),
            PopoverAnchor::AboveDock {
                anchor_x_dip: 500.0,
                dock_top_y_dip: layout.dock_top_y_dip(),
            },
            0,
            0,
            layout,
            1.5,
        );
        let (_, dock_triggers) = dock_target.resolve_physical_rects();
        assert_eq!(dock_triggers.len(), 1);
        // Centered around x = 500 * 1.5 = 750 px.
        assert!(dock_triggers[0].contains(750, 1050));
        assert!(!dock_triggers[0].contains(200, 1050));
    }

    #[test]
    fn cursor_within_tray_icon_checks_dip_bounds_at_fractional_scale() {
        // anchor_x_dip = 1000.0, scale = 1.5, menubar at (0, 0) -> center x = 1500px, half-width = 13 DIP = 19.5px
        assert!(cursor_within_tray_icon((1500, 21), (0, 0), 1.5, 1000.0));
        assert!(cursor_within_tray_icon((1518, 0), (0, 0), 1.5, 1000.0));
        // Outside horizontally (moved to volume pill)
        assert!(!cursor_within_tray_icon((1540, 21), (0, 0), 1.5, 1000.0));
        // Outside vertically (below 28 DIP = 42px)
        assert!(!cursor_within_tray_icon((1500, 45), (0, 0), 1.5, 1000.0));
    }
}
