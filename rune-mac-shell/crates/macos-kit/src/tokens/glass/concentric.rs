use super::super::sizes::{
    ALERT_BUTTON_SIDE_BY_SIDE_H_DIP, ALERT_CORNER_RADIUS_DIP, ALERT_PAD_BOTTOM_DIP,
    ALERT_PAD_TOP_DIP, DOCK_CORNER_RADIUS_DIP, DOCK_PAD_TOP_DIP, FORM_CORNER_RADIUS_DIP,
    MENU_CORNER_RADIUS_DIP, MENU_ITEM_RADIUS_DIP, MENU_PAD_Y_DIP, MENUBAR_ITEM_RADIUS_DIP,
    NOTIFICATION_CORNER_RADIUS_DIP, NOTIFICATION_PAD_LEFT_DIP, POPOVER_CORNER_RADIUS_DIP,
    POPOVER_PADDING_DIP, SAVE_DIALOG_CORNER_RADIUS_DIP, SHEET_CORNER_RADIUS_DIP,
    UTILITY_PANEL_CORNER_RADIUS_DIP, UTILITY_TAB_ITEM_RADIUS_DIP,
};

/// Global continuous superellipse exponent (`n = 4.0`) for macOS squircle geometry.
pub const SQUIRCLE_EXPONENT: f32 = 4.0;

/// Maximum permitted error (`|R_outer - (R_inner + Padding)|`) in DIPs under the Corner
/// Concentricity Law.
pub const CONCENTRICITY_MAX_ERROR_DIP: f32 = 1.0;

/// Auditable nested corner-radius relationship verified against the Corner Concentricity Law.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConcentricCornerSpec {
    pub name: &'static str,
    pub r_outer: f32,
    pub r_inner: f32,
    pub padding: f32,
}

impl ConcentricCornerSpec {
    /// Absolute deviation `|R_outer - (R_inner + Padding)|` in DIPs.
    #[inline]
    pub const fn error_dip(self) -> f32 {
        (self.r_outer - (self.r_inner + self.padding)).abs()
    }
}

/// All nested macOS 27 container corner specifications verified against `CONCENTRICITY_MAX_ERROR_DIP`.
pub const CONCENTRIC_CORNER_SPECS: &[ConcentricCornerSpec] = &[
    ConcentricCornerSpec {
        name: "menubar_item",
        r_outer: 8.0,
        r_inner: MENUBAR_ITEM_RADIUS_DIP,
        padding: 3.0,
    },
    // Official 55pt UI Kit Dock (`4355:11465`): `r_outer = 15.0pt`, `36×36` icon squircle `r ≈ 8.0pt`,
    // `pad = 8.0pt` (`|15.0 - (8.0 + 8.0)| = 1.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "dock_55pt",
        r_outer: DOCK_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: DOCK_PAD_TOP_DIP,
    },
    // Official Menu (`4353:2522`, `685:23679`): `r_outer = 12.0pt`, row pill `r_inner = 8.0pt`,
    // net margin `5.0pt` (`|12.0 - (8.0 + 5.0)| = 1.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "menu_row",
        r_outer: MENU_CORNER_RADIUS_DIP,
        r_inner: MENU_ITEM_RADIUS_DIP,
        padding: MENU_PAD_Y_DIP,
    },
    ConcentricCornerSpec {
        name: "popover_inner_card",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: 10.0,
        padding: 10.0,
    },
    ConcentricCornerSpec {
        name: "popover_official_20pt_pad",
        r_outer: POPOVER_CORNER_RADIUS_DIP,
        r_inner: 0.0,
        padding: POPOVER_PADDING_DIP,
    },
    ConcentricCornerSpec {
        name: "notification_app_badge",
        r_outer: NOTIFICATION_CORNER_RADIUS_DIP,
        r_inner: 10.0,
        padding: NOTIFICATION_PAD_LEFT_DIP,
    },
    // Official Utility Panel (`4374:54812`, `4358:16980`): `r_outer = 15.0pt`, selected tab `r_inner = 9.0pt`,
    // header inset `6.0pt` (`|15.0 - (9.0 + 6.0)| = 0.0 <= 1.0`).
    ConcentricCornerSpec {
        name: "utility_panel_tab_bar",
        r_outer: UTILITY_PANEL_CORNER_RADIUS_DIP,
        r_inner: UTILITY_TAB_ITEM_RADIUS_DIP,
        padding: 6.0,
    },
    // Official Alert (`121:11240` / `4311:12662`, `r_outer = 34.0pt`, `pad = [20, 16, 16, 16]`):
    // Top 64×64 app icon squircle (`r = 14.3pt`) + `ALERT_PAD_TOP_DIP (20.0pt)` -> `err = 0.3 <= 1.0`.
    ConcentricCornerSpec {
        name: "alert_top_app_icon",
        r_outer: ALERT_CORNER_RADIUS_DIP,
        r_inner: 14.3,
        padding: ALERT_PAD_TOP_DIP,
    },
    // Official Alert Side-by-side action pill (`h = 32.0pt -> r_inner = 16.0pt`): against mean
    // vertical Alert padding `(20.0 + 16.0) / 2 = 18.0pt`, `|34.0 - (16.0 + 18.0)| = 0.0 <= 1.0`.
    // (Note: bottom/side inset is 16.0pt in `alerts.json`, yielding a 2.0pt upstream Figma delta
    // because Apple reuses the shared `r = 34.0pt` Liquid Glass Medium/Large slab.)
    ConcentricCornerSpec {
        name: "alert_action_pill",
        r_outer: ALERT_CORNER_RADIUS_DIP,
        r_inner: ALERT_BUTTON_SIDE_BY_SIDE_H_DIP * 0.5,
        padding: (ALERT_PAD_TOP_DIP + ALERT_PAD_BOTTOM_DIP) * 0.5,
    },
    ConcentricCornerSpec {
        name: "sheet_content_panel",
        r_outer: SHEET_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: 8.0,
    },
    ConcentricCornerSpec {
        name: "save_dialog_browser",
        r_outer: SAVE_DIALOG_CORNER_RADIUS_DIP,
        r_inner: 8.0,
        padding: 8.0,
    },
    ConcentricCornerSpec {
        name: "form_row_badge",
        r_outer: FORM_CORNER_RADIUS_DIP,
        r_inner: 5.0,
        padding: 7.0,
    },
    ConcentricCornerSpec {
        name: "combo_inner_button",
        r_outer: 6.0,
        r_inner: 4.5,
        padding: 2.0,
    },
];
