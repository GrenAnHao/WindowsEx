//! Monitor anchoring context and physical rect helpers for Dock and MenuBar popovers.

use shell_compositor::{
    MonitorBoundsPx, PopoverAnchor, RectPx, compute_popover_rect_px,
    expand_card_rect_with_shadow_margin_px,
};
use shell_win32::MonitorMetrics;

use crate::layout::ShellWindowLayout;
use crate::state::ShellRuntime;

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
