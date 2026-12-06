use rune::Tx;

use super::model::StudioState;
use super::types::{OverlayKind, StudioPageId};

impl StudioState {
    /// Synchronizes every `TextEdit` across the sidebar, Inputs page, Optical Lab, and modal/inline
    /// `SaveDialog`s against the single global [`FocusManager`] so at most ONE control holds focus.
    pub fn sync_all_focus(&mut self) {
        self.search_edit.focused = self.focus.is_focused("studio-sidebar-search");
        self.demo_rest_edit.focused = self.focus.is_focused("inp-demo-rest");
        self.demo_hover_edit.focused = self.focus.is_focused("inp-demo-hover");
        self.demo_solid_edit.focused = self.focus.is_focused("inp-demo-focus-solid");
        self.demo_breath_edit.focused = self.focus.is_focused("inp-demo-focus-breath");
        self.text_edit.focused = self.focus.is_focused("inp-text");
        self.secure_edit.focused = self.focus.is_focused("inp-secure");
        self.search_content_edit.focused = self.focus.is_focused("inp-search-content");
        self.search_demo_edit.focused = self.focus.is_focused("inp-search-pill");
        self.search_dialog_edit.focused = self.focus.is_focused("inp-search-rect");
        self.combo_edit.focused = self.focus.is_focused("inp-combo");
        self.lab_search_edit.focused = self.focus.is_focused("lab-live-search");
        self.lab_input_edit.focused = self.focus.is_focused("lab-live-textfield");
        self.modal_save_dialog.sync_focus(&self.focus);
        self.inline_save_dialog.sync_focus(&self.focus);
    }

    /// Synchronizes modal & inline `SaveDialog` (and all studio text fields) with [`FocusManager`].
    pub fn sync_dialog_focus(&mut self) {
        self.sync_all_focus();
    }

    /// Returns `true` strictly when the currently focused widget in [`FocusManager`] is a text
    /// input field (never for `MacTable`, `MacList`, or `MacOutlineView`).
    pub fn is_any_text_field_focused(&self) -> bool {
        let Some(id) = self.focus.focused().map(|w| w.as_str()) else {
            return false;
        };
        matches!(
            id,
            "studio-sidebar-search"
                | "inp-demo-rest"
                | "inp-demo-hover"
                | "inp-demo-focus-solid"
                | "inp-demo-focus-breath"
                | "inp-text"
                | "inp-secure"
                | "inp-search-content"
                | "inp-search-pill"
                | "inp-search-rect"
                | "inp-combo"
                | "lab-live-search"
                | "lab-live-textfield"
        ) || id == self.modal_save_dialog.filename_id().as_str()
            || id == self.modal_save_dialog.tags_id().as_str()
            || id == self.inline_save_dialog.filename_id().as_str()
            || id == self.inline_save_dialog.tags_id().as_str()
    }

    /// Moves window-wide exclusive focus to `widget_id` (or blurs when `None`), synchronizes all
    /// `TextEdit` focus flags, and arms the `500 ms` solid caret window when focusing a text field.
    pub fn set_widget_focus(&mut self, widget_id: Option<&str>) {
        let changed = match widget_id {
            Some(id) => self.focus.focus(id),
            None => self.focus.blur(),
        };
        self.sync_all_focus();
        if self.is_any_text_field_focused() {
            if changed {
                self.caret_blink.notify_activity();
                self.caret_was_solid = true;
            }
        } else {
            self.caret_was_solid = true;
        }
    }

    /// `Tx`-aware exclusive focus setter: updates the single global [`FocusManager`], syncs every
    /// `TextEdit::focused` flag, and immediately calls `tx.blur()` when releasing focus (`None`)
    /// so Rune's underlying text input focus and caret never outlive model focus.
    pub fn set_widget_focus_tx(&mut self, widget_id: Option<&str>, tx: &mut Tx) {
        self.set_widget_focus(widget_id);
        if widget_id.is_none() {
            tx.blur();
        }
    }

    /// Closes all transient dropdown menus / popovers on the Inputs & Steppers page.
    pub fn close_inputs_popups(&mut self) {
        self.combo_open = false;
        self.popup_open = false;
        self.popup_chevron_open = false;
        self.pulldown_open = false;
        self.well_open = false;
    }

    /// Counts how many `TextEdit` models across the entire Studio window currently have
    /// `focused == true` (must NEVER exceed `1` under Global Single-Responder Exclusivity).
    pub fn focused_text_edit_count(&self) -> usize {
        let edits = [
            self.search_edit.focused,
            self.demo_rest_edit.focused,
            self.demo_hover_edit.focused,
            self.demo_solid_edit.focused,
            self.demo_breath_edit.focused,
            self.text_edit.focused,
            self.secure_edit.focused,
            self.search_content_edit.focused,
            self.search_demo_edit.focused,
            self.search_dialog_edit.focused,
            self.combo_edit.focused,
            self.lab_search_edit.focused,
            self.lab_input_edit.focused,
            self.modal_save_dialog.filename.focused,
            self.modal_save_dialog.tags.focused,
            self.inline_save_dialog.filename.focused,
            self.inline_save_dialog.tags.focused,
        ];
        edits.into_iter().filter(|&f| f).count()
    }

    /// Cycles focus (`Tab` / `Shift+Tab`) between fields of the active Save Dialog, Inputs page,
    /// or Chrome & Containers data lists (`MacTable` / `MacList` / `MacOutlineView`).
    pub fn cycle_dialog_focus(&mut self, backwards: bool) -> bool {
        let order: Vec<String> = if self.active_overlay == OverlayKind::SaveDialog {
            vec![
                self.modal_save_dialog.filename_id().as_str().to_owned(),
                self.modal_save_dialog.tags_id().as_str().to_owned(),
            ]
        } else if self.active_page == StudioPageId::Overlays {
            vec![
                self.inline_save_dialog.filename_id().as_str().to_owned(),
                self.inline_save_dialog.tags_id().as_str().to_owned(),
            ]
        } else if self.active_page == StudioPageId::Inputs {
            vec![
                "inp-text".to_owned(),
                "inp-secure".to_owned(),
                "inp-search-content".to_owned(),
                "inp-search-pill".to_owned(),
                "inp-search-rect".to_owned(),
                "inp-combo".to_owned(),
            ]
        } else if self.active_page == StudioPageId::Containers {
            vec![
                "cont-table".to_owned(),
                "cont-list".to_owned(),
                "cont-outline".to_owned(),
            ]
        } else {
            return false;
        };
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        let moved = self.focus.focus_cycle(&refs, backwards).is_some();
        self.sync_all_focus();
        if moved && self.is_any_text_field_focused() {
            self.caret_blink.notify_activity();
            self.caret_was_solid = true;
        }
        moved
    }

    /// `Tx`-aware variant of [`Self::cycle_dialog_focus`] that also routes Rune's runtime keyboard
    /// focus to the newly focused widget so typing and arrow keys follow immediately.
    pub fn cycle_dialog_focus_tx(&mut self, backwards: bool, tx: &mut Tx) -> bool {
        if !self.cycle_dialog_focus(backwards) {
            return false;
        }
        if let Some(id) = self.focus.focused().map(|w| w.as_str().to_owned()) {
            tx.focus(id, false);
        }
        true
    }

    /// Returns `true` when the currently focused control is a `MacSearchField` with non-empty text
    /// so its dual-stage `Escape` clears text while preserving focus before root blur runs.
    pub fn focused_search_has_text(&self) -> bool {
        match self.focus.focused().map(|w| w.as_str()) {
            Some("studio-sidebar-search") => !self.search_edit.text.is_empty(),
            Some("inp-search-content") => !self.search_content_edit.text.is_empty(),
            Some("inp-search-pill") => !self.search_demo_edit.text.is_empty(),
            Some("inp-search-rect") => !self.search_dialog_edit.text.is_empty(),
            Some("lab-live-search") => !self.lab_search_edit.text.is_empty(),
            _ => false,
        }
    }
}
