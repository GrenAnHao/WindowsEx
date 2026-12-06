//! Tray icon rectangle tracking, fallback icon geometry resolution, and below-MenuBar
//! popup containment checks.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use shell_ui::{MENUBAR_TRAY_ITEM_W_DIP, TrayRectCallback};
use shell_win32::{ExternalTrayPopupDetector, ScreenRectPx};

use crate::layout::ShellWindowLayout;
use crate::popovers::PopoverMonitorContext;
use crate::state::ShellRuntime;

/// Returns `true` strictly when `cursor_px` lies at or below `menubar_rect_px.bottom` AND inside
/// an active external tray popup rectangle (expanded by `margin_px` for downward seam traversal).
///
/// Enforcing `cursor_px.1 >= menubar_rect_px.bottom` ensures a flyout flush with the MenuBar
/// bottom edge (`popup.top == menubar.bottom`) never bleeds `margin_px` upward into the MenuBar
/// strip to suppress `NIN_POPUPCLOSE` during horizontal glides across the top bar.
#[inline]
pub(crate) fn is_cursor_inside_tray_popup_below_menubar(
    detector: &ExternalTrayPopupDetector,
    cursor_px: (i32, i32),
    menubar_rect_px: ScreenRectPx,
    margin_px: i32,
) -> bool {
    cursor_px.1 >= menubar_rect_px.bottom
        && detector.is_cursor_inside_active_popup_with_margin(cursor_px, margin_px)
}

#[inline]
pub(super) fn menubar_rect_from_layout(layout: ShellWindowLayout) -> ScreenRectPx {
    ScreenRectPx::new(
        layout.menubar_pos_px.0,
        layout.menubar_pos_px.1,
        layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
        layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
    )
}

pub(super) fn lookup_stored_tray_icon_rect_px(
    tray_id: &str,
    is_primary: bool,
    local_rects: &RwLock<HashMap<String, ScreenRectPx>>,
    runtime: &ShellRuntime,
) -> Option<ScreenRectPx> {
    local_rects
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(tray_id)
        .copied()
        .or_else(|| {
            if is_primary {
                runtime
                    .tray_screen_rects
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .items
                    .get(tray_id)
                    .copied()
            } else {
                None
            }
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_tray_icon_rect_px(
    tray_id: &str,
    anchor_x_dip: f32,
    is_primary: bool,
    layout: ShellWindowLayout,
    scale: f32,
    menubar_rect_px: ScreenRectPx,
    local_rects: &RwLock<HashMap<String, ScreenRectPx>>,
    runtime: &ShellRuntime,
) -> ScreenRectPx {
    let stored = lookup_stored_tray_icon_rect_px(tray_id, is_primary, local_rects, runtime);
    stored.filter(|r| !r.is_empty()).unwrap_or_else(|| {
        let half_w = (MENUBAR_TRAY_ITEM_W_DIP * 0.5 * scale).round() as i32;
        let cx = layout.menubar_pos_px.0 + (anchor_x_dip * scale).round() as i32;
        ScreenRectPx::new(
            cx - half_w,
            menubar_rect_px.top,
            cx + half_w,
            menubar_rect_px.bottom,
        )
    })
}

pub(super) fn build_tray_rect_callback(
    is_primary: bool,
    monitor_ctx_provider: Arc<dyn Fn() -> PopoverMonitorContext + Send + Sync>,
    local_tray_rects: Arc<RwLock<HashMap<String, ScreenRectPx>>>,
    runtime: Arc<ShellRuntime>,
) -> TrayRectCallback {
    Arc::new(move |id: Option<&str>, rect_dip: [f32; 4]| {
        let rect_px = if rect_dip[2] <= 0.0 || rect_dip[3] <= 0.0 {
            ScreenRectPx::new(0, 0, 0, 0)
        } else {
            let layout = monitor_ctx_provider().dock_layout;
            let scale = layout.scale.max(0.5) as f32;
            let ox = layout.menubar_pos_px.0 as f32;
            let left = (ox + rect_dip[0] * scale).round() as i32;
            let right = (ox + (rect_dip[0] + rect_dip[2]) * scale).round() as i32;
            let top = layout.menubar_pos_px.1;
            let bottom = layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32;
            ScreenRectPx::new(left, top, right, bottom)
        };
        if let Some(tray_id) = id {
            let mut local = local_tray_rects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if rect_px.is_empty() {
                local.remove(tray_id);
            } else {
                local.insert(tray_id.to_string(), rect_px);
            }
        }
        if is_primary {
            runtime.update_tray_screen_rect(id, rect_px);
        }
    })
}
