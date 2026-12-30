//! `PopoverController` struct definition, constructors, and read-only geometry/status queries.

use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use rune::WindowHandle;
use shell_compositor::{
    HostBackdropController, MenuSurfaceSubclass, OutsideClickDismissGuard, PopoverAnchor,
    PopoverDismissTarget, RectPx,
};
use shell_ui::{
    MenuBarTriggerKind, MenuItemHit, MenuSubmenuSide, POPOVER_SHADOW_MARGIN_DIP, PopoverContent,
    compute_menu_submenu_layout_dip, compute_popover_size_dip, hit_test_menu_item_at,
    hit_test_menu_with_submenu_at,
};
use shell_win32::MonitorMetrics;

use super::super::volume_hud::VolumeHudController;
use super::monitor_context::PopoverMonitorContext;
use super::source::ActivePopoverSource;

pub(super) struct PendingPopoverShow {
    pub(super) source: ActivePopoverSource,
    pub(super) anchor: PopoverAnchor,
    pub(super) monitor_ctx: Option<PopoverMonitorContext>,
    pub(super) size_dip: (f32, f32),
    pub(super) corner_radius_dip: f32,
    pub(super) needs_dismiss_guard: bool,
    pub(super) dismiss_generation: u64,
}

pub(super) type SliderRectDipSlot = Arc<Mutex<Option<(f32, f32, f32, f32)>>>;

/// Live Win32 compositor and dismiss-guard controller for the shared `PopoverWindow`.
///
/// In live mode (`release_on_close = true`), `PopoverWindow` uses Rune's
/// `.windowless().release_gpu_when_closed()` so zero SwapChain/Renderer/HostBackdrop memory is
/// held while hidden; opening recreates the HWND lazily and closing releases GPU surfaces immediately.
pub struct PopoverController {
    pub(super) window_handle: Option<WindowHandle>,
    pub(super) hwnd: isize,
    pub(super) dpi_scale: f32,
    pub(super) surface_subclass: Option<Arc<Mutex<MenuSurfaceSubclass>>>,
    pub(super) backdrop: Option<HostBackdropController>,
    pub(super) dismiss_guard: Option<OutsideClickDismissGuard>,
    pub(super) volume_hud: Option<Weak<Mutex<VolumeHudController>>>,
    pub(super) slider_rect_win_dip: SliderRectDipSlot,
    pub(crate) active_source: Option<ActivePopoverSource>,
    pub(crate) active_content: Option<PopoverContent>,
    pub(super) active_card_rect_px: Option<RectPx>,
    pub(super) active_open_submenu: Option<usize>,
    pub(super) active_submenu_side: MenuSubmenuSide,
    pub(super) active_parent_card_rect_px: Option<RectPx>,
    pub(super) active_submenu_card_rect_px: Option<RectPx>,
    pub(super) active_dismiss_target: Option<PopoverDismissTarget>,
    pub(super) last_anchor: Option<PopoverAnchor>,
    pub(super) last_monitor_ctx: Option<PopoverMonitorContext>,
    pub(super) dismiss_generation: u64,
    pub(super) tooltip_generation: u64,
    pub(super) consumed_toggle: bool,
    pub(crate) last_hover_switch_at: Option<Instant>,
    pub(super) deferred_release_at: Option<Instant>,
    pub(super) release_on_close: bool,
    pub(super) pending_show: Option<PendingPopoverShow>,
    pub(super) launcher_hotkey_label: String,
    pub(super) pause_dismiss_guard_override: bool,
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
            pause_dismiss_guard_override: false,
        }
    }

    /// Links the `VolumeHudController` so opening Control Center immediately hides any visible
    /// Volume HUD without leaving an empty glass box.
    pub fn set_volume_hud(&mut self, volume_hud: Weak<Mutex<VolumeHudController>>) {
        self.volume_hud = Some(volume_hud);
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

    /// Closes the popover only when it is currently displaying a [`ActivePopoverSource::DockWindowFan`]
    /// (hides visually right away and defers DX12 SwapChain teardown to avoid hover-switch GPU thrash).
    #[allow(dead_code)]
    pub fn close_window_fan_only(&mut self, runtime: &crate::state::ShellRuntime) {
        if self.is_window_fan_open() {
            self.close_deferred(runtime);
        }
    }

    /// Returns the active MenuBar trigger kind if a MenuBar dropdown / Control Center / About PC
    /// popover is currently open (returns `None` for Dock popovers and tray tooltips).
    pub fn active_menubar_trigger(&self) -> Option<MenuBarTriggerKind> {
        self.active_source
            .as_ref()
            .and_then(ActivePopoverSource::menubar_trigger_kind)
    }

    pub fn launcher_hotkey_label(&self) -> &str {
        &self.launcher_hotkey_label
    }

    /// Temporarily forces `OutsideClickDismissGuard` paused (e.g. during cross-window widget
    /// drag-out or while a native modal folder picker dialog is open).
    pub fn set_dismiss_guard_override(&mut self, paused: bool, runtime: &crate::state::ShellRuntime) {
        self.pause_dismiss_guard_override = paused;
        self.sync_dismiss_guard_paused(runtime);
    }

    /// Returns `true` when physical screen coordinate `(sx, sy)` falls inside any open popover card.
    pub fn is_screen_point_inside_card(&self, sx: i32, sy: i32) -> bool {
        self.active_card_rects_px()
            .iter()
            .any(|r| sx >= r.left && sx < r.right && sy >= r.top && sy < r.bottom)
    }
}
