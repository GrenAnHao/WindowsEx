//! Interactive `MacSaveDialog` specimen (modal and inline), with its pop-up menus and text fields.

use macos_kit::controls::{MacPopUpButton, MacTextField};
use macos_kit::icons::MacIcon;
use macos_kit::overlay_host::{SaveDialogPopupKind, notify_overlay_opened};
use macos_kit::overlays::{MacSaveDialog, SaveDialogSize};
use macos_kit::{ControlSize, ControlState, MacLanguage};
use rune::El;

use crate::state::{OverlayKind, StudioState};

/// Localized `File Format` pop-up menu options shared by modal and inline `MacSaveDialog`s.
pub fn save_format_options(lang: MacLanguage) -> [&'static str; 4] {
    match lang {
        MacLanguage::En => [
            "JSON Design Tokens (.json)",
            "Rich Text Document (.rtf)",
            "Plain Text (.txt)",
            "SVG Vector Bundle (.svg)",
        ],
        MacLanguage::Zh => [
            "JSON 设计规范 (.json)",
            "多信息文本文稿 (.rtf)",
            "纯文本文稿 (.txt)",
            "SVG 矢量包 (.svg)",
        ],
    }
}

/// Localized `Where` folder pop-up menu options shared by modal and inline `MacSaveDialog`s.
pub fn save_location_options(lang: MacLanguage) -> [&'static str; 4] {
    match lang {
        MacLanguage::En => ["Documents", "Desktop", "Downloads", "iCloud Drive"],
        MacLanguage::Zh => ["文稿", "桌面", "下载", "iCloud 云盘"],
    }
}

fn build_filename_field(state: &StudioState, is_modal: bool, field_w: f32) -> El {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let fn_id = inst.filename_id();
    let fn_key = fn_id.as_str().to_owned();
    let fn_focus_id = fn_key.clone();
    let fn_focused = state.focus.is_focused(fn_id.as_str());
    MacTextField::new(&inst.filename)
        .key(fn_key)
        .label(theme.tr("Save As", "存储为"))
        .width(Some(field_w))
        .size(ControlSize::Medium)
        .state(if fn_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .on_focus(move |s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some(&fn_focus_id));
            } else if s.focus.is_focused(&fn_focus_id) {
                s.set_widget_focus(None);
            }
        })
        .on_edit(move |s: &mut StudioState| {
            if is_modal {
                &mut s.modal_save_dialog.filename
            } else {
                &mut s.inline_save_dialog.filename
            }
        })
        .build(theme)
}

fn build_tags_field(state: &StudioState, is_modal: bool, field_w: f32) -> El {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let tags_id = inst.tags_id();
    let tags_key = tags_id.as_str().to_owned();
    let tags_focus_id = tags_key.clone();
    let tags_focused = state.focus.is_focused(tags_id.as_str());
    MacTextField::new(&inst.tags)
        .key(tags_key)
        .label(theme.tr("Tags", "标签"))
        .width(Some(field_w))
        .size(ControlSize::Medium)
        .placeholder(theme.tr("Add Tags…", "添加标签…"))
        .state(if tags_focused {
            ControlState::Focus
        } else {
            ControlState::Rest
        })
        .on_focus(move |s: &mut StudioState, focused, _tx| {
            if focused {
                s.set_widget_focus(Some(&tags_focus_id));
            } else if s.focus.is_focused(&tags_focus_id) {
                s.set_widget_focus(None);
            }
        })
        .on_edit(move |s: &mut StudioState| {
            if is_modal {
                &mut s.modal_save_dialog.tags
            } else {
                &mut s.inline_save_dialog.tags
            }
        })
        .build(theme)
}

fn build_format_popup(
    state: &StudioState,
    is_modal: bool,
    topmost_layer: &mut Vec<El>,
) -> (El, &'static str) {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let format_opts = save_format_options(theme.language);
    let format_sel = inst.format_idx.min(format_opts.len() - 1);
    let el = MacPopUpButton::new(
        inst.format_popup_id().as_str(),
        &format_opts,
        Some(format_sel),
    )
    .size(ControlSize::Medium)
    .width(223.0)
    .baseline_align(true)
    .open(inst.open_popup == Some(SaveDialogPopupKind::FileFormat))
    .on_toggle(move |s: &mut StudioState| {
        s.toggle_save_dialog_popup(is_modal, SaveDialogPopupKind::FileFormat);
        notify_overlay_opened();
    })
    .on_select(move |s: &mut StudioState, idx, lbl| {
        let target = if is_modal {
            &mut s.modal_save_dialog
        } else {
            &mut s.inline_save_dialog
        };
        target.format_idx = idx;
        target.close_popup();
        s.overlay_menu_last_action = format!("Format: {lbl}");
    })
    .on_close(move |s: &mut StudioState| {
        if is_modal {
            s.modal_save_dialog.close_popup();
        } else {
            s.inline_save_dialog.close_popup();
        }
    })
    .build_with_layer(theme, topmost_layer);
    (el, format_opts[format_sel])
}

fn build_location_popup(
    state: &StudioState,
    is_modal: bool,
    where_w: f32,
    topmost_layer: &mut Vec<El>,
) -> (El, &'static str) {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let location_opts = save_location_options(theme.language);
    let location_sel = inst.location_idx.min(location_opts.len() - 1);
    let el = MacPopUpButton::new(
        inst.location_popup_id().as_str(),
        &location_opts,
        Some(location_sel),
    )
    .leading_icon(&MacIcon::FOLDER)
    .size(ControlSize::Medium)
    .width(where_w)
    .baseline_align(true)
    .open(inst.open_popup == Some(SaveDialogPopupKind::Location))
    .on_toggle(move |s: &mut StudioState| {
        s.toggle_save_dialog_popup(is_modal, SaveDialogPopupKind::Location);
        notify_overlay_opened();
    })
    .on_select(move |s: &mut StudioState, idx, lbl| {
        let target = if is_modal {
            &mut s.modal_save_dialog
        } else {
            &mut s.inline_save_dialog
        };
        target.location_idx = idx;
        target.close_popup();
        s.overlay_menu_last_action = format!("Where: {lbl}");
    })
    .on_close(move |s: &mut StudioState| {
        if is_modal {
            s.modal_save_dialog.close_popup();
        } else {
            s.inline_save_dialog.close_popup();
        }
    })
    .build_with_layer(theme, topmost_layer);
    (el, location_opts[location_sel])
}

/// Builds a fully interactive [`MacSaveDialog`] (either the modal instance or the inline specimen)
/// backed by its own isolated [`macos_kit::overlay_host::SaveDialogInstanceState`], global
/// [`macos_kit::overlay_host::FocusManager`], real editable [`MacTextField`]s, and real baseline-
/// aligned [`MacPopUpButton`]s emitting dropdown menus into Window-Level `TopmostFloatingLayer`.
pub fn build_interactive_save_dialog(
    state: &StudioState,
    is_modal: bool,
    topmost_layer: &mut Vec<El>,
) -> El {
    let theme = &state.theme;
    let inst = if is_modal {
        &state.modal_save_dialog
    } else {
        &state.inline_save_dialog
    };
    let kp = if is_modal { "modal-save" } else { "inline-save" };
    let dlg_key = if is_modal {
        "studio-modal-save"
    } else {
        "ov-inline-save"
    };
    let size = state.overlay_save_size;
    let field_w = if size == SaveDialogSize::Large {
        330.0
    } else {
        223.0
    };
    let where_w = if size == SaveDialogSize::Large {
        184.0
    } else {
        191.0
    };

    let filename_field = build_filename_field(state, is_modal, field_w);
    let tags_field = build_tags_field(state, is_modal, field_w);
    let (format_popup, format_label) = build_format_popup(state, is_modal, topmost_layer);
    let (location_popup, location_label) =
        build_location_popup(state, is_modal, where_w, topmost_layer);

    let mut dlg = MacSaveDialog::new(size)
        .key(dlg_key)
        .key_prefix(kp)
        .title(theme.tr("Export Palette", "存储色板"))
        .description(theme.tr(
            "Enter a filename and choose a format and destination folder.",
            "输入文件名并选择导出的格式与目标文件夹。",
        ))
        .filename(inst.filename.text.clone())
        .tags(inst.tags.text.clone())
        .file_format(format_label)
        .location(location_label)
        .filename_field(filename_field)
        .tags_field(tags_field)
        .format_popup(format_popup)
        .location_popup(location_popup)
        .delete_label(theme.tr("Revert", "复原"))
        .overlay(is_modal)
        .on_toggle_expand(|s: &mut StudioState| {
            s.overlay_save_size = if s.overlay_save_size == SaveDialogSize::Small {
                SaveDialogSize::Large
            } else {
                SaveDialogSize::Small
            };
        })
        .on_save(move |s: &mut StudioState| {
            let name = if is_modal {
                s.modal_save_dialog.close_popup();
                s.active_overlay = OverlayKind::None;
                s.modal_save_dialog.filename.text.clone()
            } else {
                s.inline_save_dialog.close_popup();
                s.inline_save_dialog.filename.text.clone()
            };
            s.overlay_menu_last_action = format!("Saved {name}");
        })
        .on_cancel(move |s: &mut StudioState| {
            if is_modal {
                s.modal_save_dialog.close_popup();
                s.active_overlay = OverlayKind::None;
            } else {
                s.inline_save_dialog.close_popup();
            }
            s.overlay_menu_last_action = "Canceled".to_owned();
        })
        .on_delete(move |s: &mut StudioState| {
            let target = if is_modal {
                &mut s.modal_save_dialog
            } else {
                &mut s.inline_save_dialog
            };
            target.filename.replace_text("Tahoe-27.tokens.json");
            target.tags.replace_text("Liquid Glass");
            target.format_idx = 0;
            target.location_idx = 0;
            target.close_popup();
            s.overlay_menu_last_action = "Reverted".to_owned();
        })
        .on_new_folder(|s: &mut StudioState| {
            s.overlay_menu_last_action = "New Folder".to_owned();
        })
        .show_new_folder(size == SaveDialogSize::Large);

    if !is_modal {
        dlg = dlg.no_shadow_margin();
    }
    dlg.build(theme)
}
