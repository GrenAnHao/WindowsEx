use crate::tokens::{
    ABOUT_PC_HEIGHT_DIP, ABOUT_PC_WIDTH_DIP, BATTERY_POPOVER_WIDTH_DIP, CC_BENTO_COL_W_DIP,
    CC_BENTO_ROW1_HEIGHT_DIP, CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP,
    CC_PAD_DIP, CC_TOGGLE_CARD_HEIGHT_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP,
    CONTROL_CENTER_WIDTH_DIP, DOWNLOADS_STACK_FOOTER_HEIGHT_DIP, DOWNLOADS_STACK_HEADER_HEIGHT_DIP,
    DOWNLOADS_STACK_MAX_ITEMS, DOWNLOADS_STACK_POPOVER_WIDTH_DIP, DOWNLOADS_STACK_ROW_HEIGHT_DIP,
    NETWORK_POPOVER_HEIGHT_DIP, NETWORK_POPOVER_WIDTH_DIP, POPOVER_MENU_FONT_SIZE_DIP,
    POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ICON_SLOT_WIDTH_DIP, POPOVER_MENU_ITEM_GAP_DIP,
    POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_HEIGHT_DIP, POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
    POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, POPOVER_MENU_TITLE_HEIGHT_DIP, VOLUME_HUD_HEIGHT_DIP,
    VOLUME_HUD_WIDTH_DIP,
};

use super::battery::compute_battery_popover_height_dip;
use super::menu::MENU_SHORTCUT_KEYCAP_W_DIP;
use super::model::{
    ControlCenterSheetKind, MenuSubmenuLayoutDip, MenuSubmenuSide, PopoverContent, PopoverMenuItem,
    control_center_sound_outputs_extra_height_dip,
};
use super::notification::{
    NC_FOOTER_HEIGHT_DIP, NC_HEADER_HEIGHT_DIP, NOTIFICATION_CENTER_WIDTH_DIP,
    compute_notification_center_list_height_dip,
};
use super::notification_widgets::compute_nc_accessory_section_height_dip;
use super::stack_editor::stack_editor_size_dip;
use super::widget_gallery::{WIDGET_GALLERY_HEIGHT_DIP, WIDGET_GALLERY_WIDTH_DIP};
use super::widget_inspector::{WIDGET_INSPECTOR_HEIGHT_DIP, WIDGET_INSPECTOR_WIDTH_DIP};
use super::widget_settings::{WIDGET_SETTINGS_HEIGHT_DIP, WIDGET_SETTINGS_WIDTH_DIP};
use super::window_fan_layout::compute_window_fan_arc_layout;

#[inline]
pub(super) fn default_cc_sheet_origin_rect(kind: ControlCenterSheetKind) -> [f32; 4] {
    match kind {
        ControlCenterSheetKind::Wired => [14.0, 14.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Wifi => [14.0, 72.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Bluetooth => [14.0, 130.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Sound => [10.0, 258.0, 300.0, CC_FULL_CARD_HEIGHT_DIP],
        ControlCenterSheetKind::StageManager => [164.0, 260.0, 146.0, CC_TOGGLE_CARD_HEIGHT_DIP],
        ControlCenterSheetKind::VisualEffects => [
            CC_PAD_DIP,
            CC_PAD_DIP + CC_BENTO_ROW1_HEIGHT_DIP + CC_GAP_DIP,
            CC_BENTO_COL_W_DIP,
            CC_TOGGLE_CARD_HEIGHT_DIP,
        ],
    }
}

/// Estimates display text width in DIPs, accounting for fullwidth CJK ideographs (`~1.08 * font_px`)
/// vs proportional Latin/ASCII glyphs (`~0.62 * font_px`).
pub(super) fn estimate_text_width_dip(s: &str, font_px: f32) -> f32 {
    s.chars()
        .map(|ch| {
            if u32::from(ch) >= 0x2E80 {
                font_px * 1.08
            } else {
                font_px * 0.62
            }
        })
        .sum()
}

/// Horizontal breathing gap (in DIPs) separating a parent menu card from its cascading submenu card.
pub const POPOVER_SUBMENU_GAP_DIP: f32 = 4.0;

/// Reserved trailing chevron width + gap (in DIPs) for [`PopoverMenuItem::Submenu`] rows.
const MENU_SUBMENU_CHEVRON_RESERVE_DIP: f32 = 24.0;

/// Computes exact `(width_dip, height_dip)` for a single menu card slice (`title` + `items`).
pub(super) fn compute_single_menu_size_dip(
    title: Option<&str>,
    items: &[PopoverMenuItem],
) -> (f32, f32) {
    let has_check_gutter = items
        .iter()
        .any(|it| matches!(it, PopoverMenuItem::Action { checked: true, .. }));
    let check_w = if has_check_gutter {
        POPOVER_MENU_ICON_SLOT_WIDTH_DIP
    } else {
        8.0
    };
    let mut max_text_w = 0.0_f32;
    if let Some(t) = title {
        max_text_w = max_text_w.max(check_w + estimate_text_width_dip(t, 12.0) + 28.0);
    }
    for item in items {
        match item {
            PopoverMenuItem::Action {
                label, shortcut, ..
            } => {
                let label_w = estimate_text_width_dip(label, POPOVER_MENU_FONT_SIZE_DIP);
                let shortcut_w = shortcut.as_ref().map_or(0.0, |s| {
                    if !s.contains('+') && s.chars().count() <= 4 {
                        (s.chars().count() as f32) * (MENU_SHORTCUT_KEYCAP_W_DIP + 1.0) + 18.0
                    } else {
                        estimate_text_width_dip(s, POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP) + 22.0
                    }
                });
                max_text_w = max_text_w.max(check_w + 38.0 + label_w + shortcut_w);
            }
            PopoverMenuItem::Submenu { label, .. } => {
                let label_w = estimate_text_width_dip(label, POPOVER_MENU_FONT_SIZE_DIP);
                max_text_w =
                    max_text_w.max(check_w + 38.0 + label_w + MENU_SUBMENU_CHEVRON_RESERVE_DIP);
            }
            PopoverMenuItem::Header(text) => {
                max_text_w =
                    max_text_w.max(32.0 + estimate_text_width_dip(text, POPOVER_MENU_FONT_SIZE_DIP));
            }
            PopoverMenuItem::Separator => {}
        }
    }
    let width = max_text_w
        .ceil()
        .clamp(POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_MAX_WIDTH_DIP);

    let mut row_count = items.len();
    let mut height = POPOVER_MENU_PADDING_DIP * 2.0;
    if title.is_some() {
        height += POPOVER_MENU_TITLE_HEIGHT_DIP;
        row_count += 1;
    }
    for item in items {
        height += match item {
            PopoverMenuItem::Action { .. } | PopoverMenuItem::Submenu { .. } => {
                POPOVER_MENU_ROW_HEIGHT_DIP
            }
            PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
            PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
        };
    }
    if row_count > 1 {
        height += (row_count - 1) as f32 * POPOVER_MENU_ITEM_GAP_DIP;
    }
    (width, height.max(40.0))
}

/// Returns the maximum width (in DIPs) among all child [`PopoverMenuItem::Submenu`] panels inside
/// `content` (or `0.0` if `content` contains no submenus), allowing callers to pick Left/Right
/// expansion direction up front without mid-interaction jitter.
pub fn compute_max_submenu_width_dip(content: &PopoverContent) -> f32 {
    let PopoverContent::Menu { items, .. } = content else {
        return 0.0;
    };
    items
        .iter()
        .filter_map(|item| match item {
            PopoverMenuItem::Submenu {
                items: sub_items,
                enabled: true,
                ..
            } if !sub_items.is_empty() => Some(compute_single_menu_size_dip(None, sub_items).0),
            _ => None,
        })
        .fold(0.0_f32, f32::max)
}

/// Computes parent + optional cascading submenu rectangles, bridge corridor, and combined canvas
/// dimensions in card-local DIPs for [`PopoverContent::Menu`].
pub fn compute_menu_submenu_layout_dip(
    content: &PopoverContent,
    open_submenu_index: Option<usize>,
    side: MenuSubmenuSide,
) -> Option<MenuSubmenuLayoutDip> {
    let PopoverContent::Menu { title, items } = content else {
        return None;
    };
    let (pw, ph) = compute_single_menu_size_dip(title.as_deref(), items);
    let mut trigger_row_y = POPOVER_MENU_PADDING_DIP;
    if title.is_some() {
        trigger_row_y += POPOVER_MENU_TITLE_HEIGHT_DIP + POPOVER_MENU_ITEM_GAP_DIP;
    }

    if let Some(target_idx) = open_submenu_index
        && let Some(PopoverMenuItem::Submenu {
            items: sub_items,
            enabled: true,
            ..
        }) = items.get(target_idx)
        && !sub_items.is_empty()
    {
        for item in &items[..target_idx] {
            let row_h = match item {
                PopoverMenuItem::Action { .. } | PopoverMenuItem::Submenu { .. } => {
                    POPOVER_MENU_ROW_HEIGHT_DIP
                }
                PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
                PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
            };
            trigger_row_y += row_h + POPOVER_MENU_ITEM_GAP_DIP;
        }
        let (sw, sh) = compute_single_menu_size_dip(None, sub_items);
        let raw_sub_y = (trigger_row_y - POPOVER_MENU_PADDING_DIP).max(0.0);
        let sub_y = if ph >= sh {
            raw_sub_y.min(ph - sh)
        } else {
            0.0
        };
        let total_w = pw + POPOVER_SUBMENU_GAP_DIP + sw;
        let total_h = ph.max(sub_y + sh);
        let bridge_top = trigger_row_y.min(sub_y);
        let bridge_bottom = (trigger_row_y + POPOVER_MENU_ROW_HEIGHT_DIP).max(sub_y + sh);
        let bridge_h = (bridge_bottom - bridge_top).max(POPOVER_MENU_ROW_HEIGHT_DIP);

        let (parent_rect, submenu_rect, bridge_x) = match side {
            MenuSubmenuSide::Right => (
                [0.0, 0.0, pw, ph],
                [pw + POPOVER_SUBMENU_GAP_DIP, sub_y, sw, sh],
                pw,
            ),
            MenuSubmenuSide::Left => (
                [sw + POPOVER_SUBMENU_GAP_DIP, 0.0, pw, ph],
                [0.0, sub_y, sw, sh],
                sw,
            ),
        };
        return Some(MenuSubmenuLayoutDip {
            parent_rect,
            submenu_rect: Some(submenu_rect),
            bridge_rect: Some([bridge_x, bridge_top, POPOVER_SUBMENU_GAP_DIP, bridge_h]),
            total_size: (total_w, total_h),
            trigger_row_y,
            side,
        });
    }

    Some(MenuSubmenuLayoutDip {
        parent_rect: [0.0, 0.0, pw, ph],
        submenu_rect: None,
        bridge_rect: None,
        total_size: (pw, ph),
        trigger_row_y,
        side,
    })
}

/// Pure helper computing the exact `(width_dip, height_dip)` for any [`PopoverContent`] so
/// `shell-app` and `shell-compositor` size `PopoverWindow` and its `HostBackdrop` clip cleanly
/// with zero vertical clipping or slack.
pub fn compute_popover_size_dip(content: &PopoverContent) -> (f32, f32) {
    match content {
        PopoverContent::Menu { title, items } => {
            compute_single_menu_size_dip(title.as_deref(), items)
        }
        PopoverContent::ControlCenter(cc) => {
            let mut extra_h = 0.0_f32;
            // Row 2 always pairs Reduce Motion + Energy Saver symmetrically; Night Shift and Stage Manager share an optional row.
            if cc.night_light_enabled.is_some() || cc.stage_manager.is_some() {
                extra_h += CC_TOGGLE_CARD_HEIGHT_DIP + CC_GAP_DIP;
            }
            if cc.brightness_percent.is_some() {
                extra_h += CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP;
            }
            extra_h += control_center_sound_outputs_extra_height_dip(cc);
            (
                CONTROL_CENTER_WIDTH_DIP,
                CONTROL_CENTER_TOTAL_HEIGHT_DIP + extra_h,
            )
        }
        PopoverContent::NetworkMenu(_) => (NETWORK_POPOVER_WIDTH_DIP, NETWORK_POPOVER_HEIGHT_DIP),
        PopoverContent::NotificationCenter(nc) => {
            let (list_h, _) = compute_notification_center_list_height_dip(nc);
            let acc_h = compute_nc_accessory_section_height_dip(nc);
            // Top/bottom padding (20) + header (34) + optional accessory shelf + gap (10) + list/empty + gap (10) + sep (1) + gap (6) + footer (30)
            let height = CC_PAD_DIP * 2.0
                + NC_HEADER_HEIGHT_DIP
                + acc_h
                + CC_GAP_DIP
                + list_h
                + CC_GAP_DIP
                + 1.0
                + 6.0
                + NC_FOOTER_HEIGHT_DIP;
            (NOTIFICATION_CENTER_WIDTH_DIP, height)
        }
        PopoverContent::Battery(b) => (
            BATTERY_POPOVER_WIDTH_DIP,
            compute_battery_popover_height_dip(b),
        ),
        PopoverContent::AboutPc(_) => (ABOUT_PC_WIDTH_DIP, ABOUT_PC_HEIGHT_DIP),
        PopoverContent::Tooltip(label) => {
            let width = (estimate_text_width_dip(label, 12.0) + 22.0)
                .ceil()
                .clamp(48.0, 280.0);
            (width, 26.0)
        }
        PopoverContent::VolumeHud { .. } => (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP),
        PopoverContent::DownloadsStack { items, .. } => {
            let visible_rows = items.len().clamp(1, DOWNLOADS_STACK_MAX_ITEMS);
            let height = POPOVER_MENU_PADDING_DIP * 2.0
                + DOWNLOADS_STACK_HEADER_HEIGHT_DIP
                + POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP * 2.0
                + (visible_rows as f32) * DOWNLOADS_STACK_ROW_HEIGHT_DIP
                + DOWNLOADS_STACK_FOOTER_HEIGHT_DIP;
            (DOWNLOADS_STACK_POPOVER_WIDTH_DIP, height)
        }
        PopoverContent::WindowFan { windows, .. } => {
            let layout = compute_window_fan_arc_layout(windows);
            (layout.stage_w, layout.stage_h)
        }
        PopoverContent::WidgetGallery(_) => (WIDGET_GALLERY_WIDTH_DIP, WIDGET_GALLERY_HEIGHT_DIP),
        PopoverContent::StackEditor(ed) => stack_editor_size_dip(ed),
        PopoverContent::WidgetInspector(_) => {
            (WIDGET_INSPECTOR_WIDTH_DIP, WIDGET_INSPECTOR_HEIGHT_DIP)
        }
        PopoverContent::WidgetSettings(_) => {
            (WIDGET_SETTINGS_WIDTH_DIP, WIDGET_SETTINGS_HEIGHT_DIP)
        }
    }
}
