//! Cascading submenu geometry synchronization (`WM_NCHITTEST`, dual `HostBackdrop`, and
//! `OutsideClickDismissGuard` bounds).

use shell_compositor::{
    RectPx, expand_card_rect_with_shadow_margin_px, show_popover_window_with_regions,
};
use shell_ui::{
    MenuSubmenuLayoutDip, POPOVER_SHADOW_MARGIN_DIP, compute_menu_submenu_layout_dip,
    popover_corner_radius_dip,
};

use crate::state::ShellRuntime;

use super::state::PopoverController;

struct SubmenuRegionGeometry {
    outer_rect_px: RectPx,
    interactive_client_rects: Vec<RectPx>,
    backdrop_regions: Vec<(f32, f32, f32, f32, f32)>,
    submenu_screen_px: Option<RectPx>,
    bridge_screen_px: Option<RectPx>,
}

fn compute_submenu_region_geometry(
    parent_screen_px: RectPx,
    layout: &MenuSubmenuLayoutDip,
    corner_radius: f32,
    scale: f32,
    shadow_margin: f32,
) -> SubmenuRegionGeometry {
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
    let (outer_rect_px, inner_group_client_px) =
        expand_card_rect_with_shadow_margin_px(group_rect_px, shadow_margin, scale);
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

    SubmenuRegionGeometry {
        outer_rect_px,
        interactive_client_rects,
        backdrop_regions,
        submenu_screen_px,
        bridge_screen_px,
    }
}

impl PopoverController {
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
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        let corner_radius = popover_corner_radius_dip(content);
        let geom = compute_submenu_region_geometry(
            parent_screen_px,
            &layout,
            corner_radius,
            scale,
            shadow_margin,
        );

        self.active_card_rect_px = Some(parent_screen_px);
        self.active_submenu_card_rect_px = geom.submenu_screen_px;

        if let Some(ref sub_arc) = self.surface_subclass
            && let Ok(sub) = sub_arc.lock()
        {
            sub.set_interactive_client_rects(&geom.interactive_client_rects);
        }

        let outer_w_dip = (geom.outer_rect_px.width() as f32) / scale;
        let outer_h_dip = (geom.outer_rect_px.height() as f32) / scale;
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((geom.outer_rect_px.left, geom.outer_rect_px.top));
        }

        let mut hidden_backdrop = None;
        let active_backdrop = if runtime.effective_backdrop_disabled() {
            if let Some(bd) = self.backdrop.as_mut() {
                let _ = bd.hide();
            }
            &mut hidden_backdrop
        } else {
            if let (Some(bd), Some(style)) = (
                self.backdrop.as_mut(),
                runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover()),
            ) {
                let _ = bd.set_style(style);
            }
            &mut self.backdrop
        };
        if let Err(err) = show_popover_window_with_regions(
            self.hwnd,
            active_backdrop,
            geom.outer_rect_px,
            &geom.backdrop_regions,
            self.dpi_scale,
        ) {
            eprintln!(
                "[shell-app] sync_submenu_geometry show_popover_window_with_regions failed: {err}"
            );
        }

        if let Some(ref mut target) = self.active_dismiss_target {
            target.fallback_popover_rect_px = parent_screen_px;
            let mut extras = Vec::with_capacity(2);
            if let Some(sub_px) = geom.submenu_screen_px {
                extras.push(sub_px);
            }
            if let Some(br_px) = geom.bridge_screen_px {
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
}
