//! [`MacSaveDialog`], [`SaveDialogSize`], [`SaveDialogButtonMetrics`], and
//! [`save_dialog_button_metrics`].

use rune::{Color, El, Icon, Spring, Transition, Vec2, col, el};

use crate::materials::{
    ShadowElevation, apply_density_glass, apply_elevation_shadow, apply_elevation_shadow_level,
    shadow_wrapper,
};
use crate::overlay_host::panel_overlay_transition;
use crate::theme::MacTheme;
use crate::tokens::sizes::{
    BUTTON_RADIUS, GLOBAL_HEIGHT, SAVE_DIALOG_CORNER_RADIUS_DIP, SAVE_DIALOG_LARGE_H_DIP,
    SAVE_DIALOG_LARGE_W_DIP, SAVE_DIALOG_SMALL_H_DIP, SAVE_DIALOG_SMALL_W_DIP,
};
use crate::tokens::{FloatingElevation, OpticalDensityTier, WINDOW_SHADOW_MARGIN_DIP};

use super::save_dialog_chrome::{SaveDialogStyles, build_save_dialog_footer};
use super::save_dialog_large::build_save_dialog_large_body;
use super::save_dialog_small::build_save_dialog_small_body;
use super::sheet::SHEET_MODAL_OVERLAY_ALPHA;

/// Official macOS 27 `Save Dialog` action button height (`24.0pt`, `Medium` control height).
pub const SAVE_DIALOG_BUTTON_H_DIP: f32 = GLOBAL_HEIGHT.medium;

/// Official macOS 27 `Save Dialog` action button corner radius (`6.0pt`, `T5-P0-03`).
pub const SAVE_DIALOG_BUTTON_RADIUS_DIP: f32 = BUTTON_RADIUS.medium;

/// Official macOS 27 `Save Dialog` action button horizontal padding (`16.0pt`, `T5-P0-03`).
pub const SAVE_DIALOG_BUTTON_PX_DIP: f32 = 16.0;

/// Official macOS 27.0.2 Save Dialog size presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SaveDialogSize {
    /// Collapsed compact Save sheet (`390 × 318`, `r = 16pt`, `171:9049`).
    #[default]
    Small,
    /// Expanded browser Save sheet (`1000 × 448`, `r = 16pt`, `174:9424` + `4361:10562`).
    Large,
}

impl SaveDialogSize {
    /// Exact official `(width, height)` in DIPs.
    #[inline]
    pub const fn dimensions(self) -> (f32, f32) {
        match self {
            Self::Small => (SAVE_DIALOG_SMALL_W_DIP, SAVE_DIALOG_SMALL_H_DIP),
            Self::Large => (SAVE_DIALOG_LARGE_W_DIP, SAVE_DIALOG_LARGE_H_DIP),
        }
    }
}

/// Deterministic button-width metrics enforcing the macOS 27.0 rule:
/// **Cancel and Save share equal width**, while **Delete** and **New Folder** hug their labels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SaveDialogButtonMetrics {
    pub cancel_width: f32,
    pub save_width: f32,
    pub delete_width: Option<f32>,
    pub button_height: f32,
    pub button_radius: f32,
    pub button_padding_x: f32,
}

fn approx_label_width(label: &str) -> f32 {
    let glyphs: f32 = label
        .chars()
        .map(|c| if u32::from(c) >= 0x2E80 { 13.8 } else { 7.6 })
        .sum();
    (glyphs + SAVE_DIALOG_BUTTON_PX_DIP * 2.0).ceil()
}

/// Computes the exact macOS 27.0 Save Dialog button metrics (`24pt` height, `r = 6pt`, `px = 16pt`,
/// `cancel_width == save_width >= 74pt`, hug-width `delete_width`).
pub fn save_dialog_button_metrics(
    cancel_label: &str,
    save_label: &str,
    delete_label: Option<&str>,
) -> SaveDialogButtonMetrics {
    let equal = approx_label_width(cancel_label)
        .max(approx_label_width(save_label))
        .max(74.0);
    let delete_width = delete_label.map(|lbl| approx_label_width(lbl).max(64.0));
    SaveDialogButtonMetrics {
        cancel_width: equal,
        save_width: equal,
        delete_width,
        button_height: SAVE_DIALOG_BUTTON_H_DIP,
        button_radius: SAVE_DIALOG_BUTTON_RADIUS_DIP,
        button_padding_x: SAVE_DIALOG_BUTTON_PX_DIP,
    }
}

/// macOS 27.0.2 Save Dialog (`Small 390×318` / `Large 1000×448`, `r = 16pt`, `24pt r = 6pt px =
/// 16pt` equal-width Cancel/Save + hug-width New Folder / Delete, `MacSplitView` `210pt` sidebar +
/// 4-col `MacOutlineView` on `Large`, `#000@0.20` modal overlay).
pub struct MacSaveDialog {
    key: Option<String>,
    key_prefix: Option<String>,
    size: SaveDialogSize,
    icon: Option<&'static Icon>,
    title: Option<String>,
    description: Option<String>,
    filename: String,
    tags: String,
    file_format: Option<String>,
    location: String,
    save_label: Option<String>,
    cancel_label: Option<String>,
    delete_label: Option<String>,
    new_folder_label: Option<String>,
    show_new_folder: Option<bool>,
    show_overlay: bool,
    shadow_margin: f32,
    filename_field: Option<El>,
    tags_field: Option<El>,
    format_popup: Option<El>,
    location_popup: Option<El>,
    on_toggle_expand: Option<Box<dyn FnOnce(El) -> El>>,
    browser_content: Option<El>,
    on_save: Option<Box<dyn FnOnce(El) -> El>>,
    on_cancel: Option<Box<dyn FnOnce(El) -> El>>,
    on_delete: Option<Box<dyn FnOnce(El) -> El>>,
    on_new_folder: Option<Box<dyn FnOnce(El) -> El>>,
}

impl Default for MacSaveDialog {
    fn default() -> Self {
        Self::new(SaveDialogSize::Small)
    }
}

impl MacSaveDialog {
    pub fn new(size: SaveDialogSize) -> Self {
        Self {
            key: None,
            key_prefix: None,
            size,
            icon: None,
            title: None,
            description: None,
            filename: "Untitled.rtf".to_string(),
            tags: String::new(),
            file_format: None,
            location: "Documents".to_string(),
            save_label: None,
            cancel_label: None,
            delete_label: None,
            new_folder_label: None,
            show_new_folder: None,
            show_overlay: false,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            filename_field: None,
            tags_field: None,
            format_popup: None,
            location_popup: None,
            on_toggle_expand: None,
            browser_content: None,
            on_save: None,
            on_cancel: None,
            on_delete: None,
            on_new_folder: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Namespaces internal slot & button keys so concurrent modal & inline dialogs never collide.
    pub fn key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = Some(prefix.into());
        self
    }

    /// Optional leading `44×44` document/app icon displayed beside the `Small` dialog header.
    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.icon = Some(glyph);
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Sets the `Subheadline/Regular` helper description shown below the title in `Small`.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = filename.into();
        self
    }

    /// Sets the `Tags` field content shown in the `Small` and `Large` form header.
    pub fn tags(mut self, tags: impl Into<String>) -> Self {
        self.tags = tags.into();
        self
    }

    /// Sets the selected `File Format` popup value (default `"Rich Text Document"`).
    pub fn file_format(mut self, format: impl Into<String>) -> Self {
        self.file_format = Some(format.into());
        self
    }

    pub fn location(mut self, location: impl Into<String>) -> Self {
        self.location = location.into();
        self
    }

    pub fn save_label(mut self, label: impl Into<String>) -> Self {
        self.save_label = Some(label.into());
        self
    }

    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = Some(label.into());
        self
    }

    /// Shows a hug-width leading destructive `Delete` button when `Some(...)`.
    pub fn delete_label(mut self, label: impl Into<String>) -> Self {
        self.delete_label = Some(label.into());
        self
    }

    /// Sets or overrides the leading `New Folder` button label (shown by default on `Large`).
    pub fn new_folder_label(mut self, label: impl Into<String>) -> Self {
        self.new_folder_label = Some(label.into());
        self.show_new_folder = Some(true);
        self
    }

    /// Explicitly shows or hides the `New Folder` button (defaults to `true` on `Large`, `false`
    /// on `Small`).
    pub fn show_new_folder(mut self, show: bool) -> Self {
        self.show_new_folder = Some(show);
        self
    }

    pub fn overlay(mut self, show: bool) -> Self {
        self.show_overlay = show;
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    /// Injects a live interactive [`crate::controls::MacTextField`] for the `Save As:` row.
    pub fn filename_field(mut self, field: El) -> Self {
        self.filename_field = Some(field);
        self
    }

    /// Injects a live interactive [`crate::controls::MacTextField`] for the `Tags:` row.
    pub fn tags_field(mut self, field: El) -> Self {
        self.tags_field = Some(field);
        self
    }

    /// Injects a live interactive [`crate::controls::MacPopUpButton`] for the `File Format:` row.
    pub fn format_popup(mut self, popup: El) -> Self {
        self.format_popup = Some(popup);
        self
    }

    /// Injects a live interactive [`crate::controls::MacPopUpButton`] for the `Where:` row.
    pub fn location_popup(mut self, popup: El) -> Self {
        self.location_popup = Some(popup);
        self
    }

    /// Wires the disclosure chevron beside `Where:` to toggle `Small <-> Large` dialog size.
    pub fn on_toggle_expand<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_toggle_expand = Some(Box::new(move |e| e.hit().on_press(f)));
        self
    }

    /// Custom directory/file browser slot shown in the body (especially [`SaveDialogSize::Large`]).
    pub fn browser_content(mut self, content: El) -> Self {
        self.browser_content = Some(content);
        self
    }

    pub fn on_save<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_save = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_cancel<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_cancel = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_delete<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_delete = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_new_folder<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.show_new_folder = Some(true);
        self.on_new_folder = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let (w, h) = self.size.dimensions();
        let title_str = self
            .title
            .unwrap_or_else(|| theme.tr("Save Document", "存储文稿").to_string());
        let desc_str = self.description.unwrap_or_else(|| {
            theme
                .tr(
                    "Enter a name and choose a location to save this file.",
                    "输入文件名并选择此文件的存储位置。",
                )
                .to_string()
        });
        let format_str = self
            .file_format
            .unwrap_or_else(|| theme.tr("Rich Text Document", "多信息文本文稿").to_string());
        let cancel_str = self
            .cancel_label
            .unwrap_or_else(|| theme.tr("Cancel", "取消").to_string());
        let save_str = self
            .save_label
            .unwrap_or_else(|| theme.tr("Save", "存储").to_string());
        let new_folder_visible = self
            .show_new_folder
            .unwrap_or(self.size == SaveDialogSize::Large);
        let new_folder_str = self
            .new_folder_label
            .unwrap_or_else(|| theme.tr("New Folder", "新建文件夹").to_string());
        let btn_metrics =
            save_dialog_button_metrics(&cancel_str, &save_str, self.delete_label.as_deref());
        let styles = SaveDialogStyles::resolve(theme);
        let kp = self.key_prefix.as_deref().unwrap_or("mac-save-dialog");

        let footer = build_save_dialog_footer(
            kp,
            new_folder_visible,
            new_folder_str,
            self.delete_label,
            cancel_str,
            save_str,
            btn_metrics,
            self.on_new_folder,
            self.on_delete,
            self.on_cancel,
            self.on_save,
            theme,
        );

        let inner_body = match self.size {
            SaveDialogSize::Small => build_save_dialog_small_body(
                kp,
                self.icon,
                title_str.clone(),
                desc_str,
                self.filename,
                self.tags,
                format_str,
                self.location,
                self.filename_field,
                self.tags_field,
                self.format_popup,
                self.location_popup,
                self.on_toggle_expand,
                footer,
                &styles,
                theme,
            ),
            SaveDialogSize::Large => build_save_dialog_large_body(
                kp,
                w,
                h,
                self.filename,
                self.tags,
                format_str,
                self.location,
                self.filename_field,
                self.tags_field,
                self.location_popup,
                self.on_toggle_expand,
                self.browser_content,
                footer,
                &styles,
                theme,
            ),
        };

        // Keep `.clip_rounded` strictly on inner `inner_body` so outer `box_shadow` stays unclipped.
        // Pre-composited Frame-0 entrance: locked 1.0 whole-layer opacity + 110 ms micro-scale
        // (`0.96 -> 1.0`) on Tier-3 `ModalPanelAndSheet` material (0.0% sharp glyph bleed).
        let (dlg_tr, dlg_enter, dlg_exit) =
            panel_overlay_transition(Vec2::new(0.5, 0.5), theme.reduce_motion);
        let mut card = col()
            .role("dialog")
            .label(title_str)
            .size(w, h)
            .radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
            .continuous_corners()
            .origin(0.5, 0.5)
            .instant_changes()
            .hit()
            .transition(dlg_tr)
            .transition_motion(dlg_enter, dlg_exit);

        if let Some(key) = self.key {
            card = card.key(key);
        }

        // Tier 3 `ModalPanelAndSheet`: fixed 36px blur sigma, Dark rgba(36,36,42,0.88) /
        // Light rgba(248,248,250,0.91) at 100% density from Frame 0.
        card = apply_density_glass(
            card,
            OpticalDensityTier::ModalPanelAndSheet,
            SAVE_DIALOG_CORNER_RADIUS_DIP,
            None,
            theme,
        );
        if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 {
            card = apply_elevation_shadow(card, FloatingElevation::Panel, theme.dark);
        } else {
            card = apply_elevation_shadow_level(card, theme, ShadowElevation::WindowActive);
        }
        card = card.child(inner_body);

        let wrapped = if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        };

        if self.show_overlay {
            let scrim_a = if theme.high_contrast {
                0.38
            } else {
                SHEET_MODAL_OVERLAY_ALPHA
            };
            el().key("mac-save-dialog-overlay")
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(scrim_a))
                .center()
                .transition(Transition::none())
                .motion(Spring::NONE)
                .child(wrapped)
        } else {
            wrapped
        }
    }
}
