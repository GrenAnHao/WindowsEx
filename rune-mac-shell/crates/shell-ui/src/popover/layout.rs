use crate::tokens::{
    ABOUT_PC_HEIGHT_DIP, ABOUT_PC_WIDTH_DIP, CC_CONNECTIVITY_ROW_HEIGHT_DIP, CC_FULL_CARD_HEIGHT_DIP,
    CC_GAP_DIP, CC_PAD_DIP, CC_TOGGLE_CARD_HEIGHT_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP,
    CONTROL_CENTER_WIDTH_DIP, DOWNLOADS_STACK_FOOTER_HEIGHT_DIP, DOWNLOADS_STACK_HEADER_HEIGHT_DIP,
    DOWNLOADS_STACK_MAX_ITEMS, DOWNLOADS_STACK_POPOVER_WIDTH_DIP, DOWNLOADS_STACK_ROW_HEIGHT_DIP,
    NETWORK_POPOVER_HEIGHT_DIP, NETWORK_POPOVER_WIDTH_DIP, POPOVER_MENU_FONT_SIZE_DIP,
    POPOVER_MENU_HEADER_HEIGHT_DIP, POPOVER_MENU_ICON_SLOT_WIDTH_DIP, POPOVER_MENU_ITEM_GAP_DIP,
    POPOVER_MENU_MAX_WIDTH_DIP, POPOVER_MENU_MIN_WIDTH_DIP, POPOVER_MENU_PADDING_DIP,
    POPOVER_MENU_ROW_HEIGHT_DIP, POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
    POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP, POPOVER_MENU_TITLE_HEIGHT_DIP, VOLUME_HUD_HEIGHT_DIP,
    VOLUME_HUD_WIDTH_DIP, WINDOW_FAN_CARD_GAP_DIP, WINDOW_FAN_CARD_HEIGHT_DIP,
    WINDOW_FAN_HEADER_GAP_DIP, WINDOW_FAN_HEADER_HEIGHT_DIP, WINDOW_FAN_MAX_CARDS,
    WINDOW_FAN_PADDING_DIP,
};

use super::menu::MENU_SHORTCUT_KEYCAP_W_DIP;
use super::model::{
    ControlCenterSheetKind, PopoverContent, PopoverMenuItem,
    control_center_sound_outputs_extra_height_dip,
};
use super::notification::{
    NC_FOOTER_HEIGHT_DIP, NC_HEADER_HEIGHT_DIP, NOTIFICATION_CENTER_WIDTH_DIP,
    compute_notification_center_list_height_dip,
};
use super::window_fan::compute_window_fan_card_width_dip;

#[inline]
pub(super) fn default_cc_sheet_origin_rect(kind: ControlCenterSheetKind) -> [f32; 4] {
    match kind {
        ControlCenterSheetKind::Wired => [14.0, 14.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Wifi => [14.0, 72.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Bluetooth => [14.0, 130.0, 138.0, CC_CONNECTIVITY_ROW_HEIGHT_DIP],
        ControlCenterSheetKind::Sound => [10.0, 258.0, 300.0, CC_FULL_CARD_HEIGHT_DIP],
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

/// Pure helper computing the exact `(width_dip, height_dip)` for any [`PopoverContent`] so
/// `shell-app` and `shell-compositor` size `PopoverWindow` and its `HostBackdrop` clip cleanly
/// with zero vertical clipping or slack.
pub fn compute_popover_size_dip(content: &PopoverContent) -> (f32, f32) {
    match content {
        PopoverContent::Menu { title, items } => {
            let mut max_text_w = 0.0_f32;
            if let Some(t) = title {
                max_text_w = max_text_w.max(estimate_text_width_dip(t, 12.0) + 28.0);
            }
            for item in items {
                match item {
                    PopoverMenuItem::Action {
                        label, shortcut, ..
                    } => {
                        let label_w = estimate_text_width_dip(label, POPOVER_MENU_FONT_SIZE_DIP);
                        let shortcut_w = shortcut.as_ref().map_or(0.0, |s| {
                            if !s.contains('+') && s.chars().count() <= 4 {
                                (s.chars().count() as f32) * (MENU_SHORTCUT_KEYCAP_W_DIP + 1.0)
                                    + 18.0
                            } else {
                                estimate_text_width_dip(s, POPOVER_MENU_SHORTCUT_FONT_SIZE_DIP)
                                    + 26.0
                            }
                        });
                        // Left icon slot (20) + horizontal padding (POPOVER_MENU_PADDING_DIP*2 + row px*2 = 22) + gap (16)
                        max_text_w = max_text_w
                            .max(POPOVER_MENU_ICON_SLOT_WIDTH_DIP + 38.0 + label_w + shortcut_w);
                    }
                    PopoverMenuItem::Header(text) => {
                        max_text_w = max_text_w
                            .max(32.0 + estimate_text_width_dip(text, POPOVER_MENU_FONT_SIZE_DIP));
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
                    PopoverMenuItem::Action { .. } => POPOVER_MENU_ROW_HEIGHT_DIP,
                    PopoverMenuItem::Header(_) => POPOVER_MENU_HEADER_HEIGHT_DIP,
                    PopoverMenuItem::Separator => POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP,
                };
            }
            if row_count > 1 {
                height += (row_count - 1) as f32 * POPOVER_MENU_ITEM_GAP_DIP;
            }
            (width, height.max(40.0))
        }
        PopoverContent::ControlCenter(cc) => {
            let mut extra_h = 0.0_f32;
            // Row 2 always pairs Reduce Motion + Energy Saver symmetrically; only Night Shift adds an optional row.
            if cc.night_light_enabled.is_some() {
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
            // Top/bottom padding (20) + header (34) + gap (10) + list/empty + gap (10) + sep (1) + gap (6) + footer (30)
            let height = CC_PAD_DIP * 2.0
                + NC_HEADER_HEIGHT_DIP
                + CC_GAP_DIP
                + list_h
                + CC_GAP_DIP
                + 1.0
                + 6.0
                + NC_FOOTER_HEIGHT_DIP;
            (NOTIFICATION_CENTER_WIDTH_DIP, height)
        }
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
            let count = windows.len().clamp(1, WINDOW_FAN_MAX_CARDS);
            let card_w = compute_window_fan_card_width_dip(count);
            let width = WINDOW_FAN_PADDING_DIP * 2.0
                + (count as f32) * card_w
                + (count.saturating_sub(1) as f32) * WINDOW_FAN_CARD_GAP_DIP;
            let height = WINDOW_FAN_PADDING_DIP * 2.0
                + WINDOW_FAN_HEADER_HEIGHT_DIP
                + WINDOW_FAN_HEADER_GAP_DIP
                + WINDOW_FAN_CARD_HEIGHT_DIP;
            (width, height)
        }
    }
}
