//! Per-instance isolated interactive overlay state controllers
//! ([`MenuInstanceState`], [`SaveDialogPopupKind`], [`SaveDialogInstanceState`]).

use std::collections::BTreeSet;

use rune::TextEdit;

use crate::controls::CaretBlinkState;
use crate::overlays::menu::{MenuConfirmFlashState, SubmenuSafeTriangle};

use super::focus_anchor::{FocusManager, WidgetId};
use super::transitions::SUBMENU_HOVER_OPEN_DELAY_MS;

/// Per-instance isolated interactive state for a [`crate::overlays::MacMenu`] (separating live
/// popup menus from persistent inline preview cards so states NEVER collide).
#[derive(Clone, Debug)]
pub struct MenuInstanceState {
    pub widget_id: WidgetId,
    pub checked_items: BTreeSet<String>,
    pub hovered_parent_id: Option<String>,
    pub hover_parent_since_secs: Option<f64>,
    pub open_submenu_id: Option<String>,
    pub safe_triangle: Option<SubmenuSafeTriangle>,
    pub confirm_flash: Option<MenuConfirmFlashState>,
    pub last_action: Option<String>,
    /// Persistent inline specimens stay mounted after leaf confirmation blink instead of closing.
    pub persistent: bool,
    pub last_clock_secs: f64,
}

impl MenuInstanceState {
    pub fn new(widget_id: impl Into<WidgetId>, persistent: bool) -> Self {
        Self {
            widget_id: widget_id.into(),
            checked_items: BTreeSet::new(),
            hovered_parent_id: None,
            hover_parent_since_secs: None,
            open_submenu_id: None,
            safe_triangle: None,
            confirm_flash: None,
            last_action: None,
            persistent,
            last_clock_secs: 0.0,
        }
    }

    pub fn with_checked(mut self, id: impl Into<String>) -> Self {
        self.checked_items.insert(id.into());
        self
    }

    #[inline]
    pub fn is_checked(&self, id: &str) -> bool {
        self.checked_items.contains(id)
    }

    pub fn toggle_checked(&mut self, id: &str) -> bool {
        if self.checked_items.contains(id) {
            self.checked_items.remove(id);
            false
        } else {
            self.checked_items.insert(id.to_owned());
            true
        }
    }

    /// Hover entered a parent item that owns a cascading submenu (`140 ms` dwell open).
    pub fn on_hover_submenu_parent(&mut self, item_id: &str, now_secs: f64) {
        self.last_clock_secs = now_secs;
        if self.open_submenu_id.as_deref() == Some(item_id) {
            self.hovered_parent_id = Some(item_id.to_owned());
            self.hover_parent_since_secs = None;
            return;
        }
        if self.hovered_parent_id.as_deref() != Some(item_id) {
            self.hovered_parent_id = Some(item_id.to_owned());
            self.hover_parent_since_secs = Some(now_secs);
        }
    }

    /// Clicking a parent `▸` item immediately opens its submenu without closing the parent menu.
    pub fn on_click_submenu_parent(&mut self, item_id: &str) {
        self.open_submenu_id = Some(item_id.to_owned());
        self.hovered_parent_id = Some(item_id.to_owned());
        self.hover_parent_since_secs = None;
    }

    /// Hover entered a regular sibling item: respects any active `180 ms` Safe Triangle corridor
    /// before closing an open submenu.
    pub fn on_hover_sibling(&mut self, pointer: Option<[f32; 2]>, now_secs: f64) {
        self.last_clock_secs = now_secs;
        self.hovered_parent_id = None;
        self.hover_parent_since_secs = None;
        if self.open_submenu_id.is_some() {
            let held = match (&mut self.safe_triangle, pointer) {
                (Some(tri), Some(pt)) => tri.should_hold_submenu(pt, now_secs),
                _ => false,
            };
            if !held {
                self.open_submenu_id = None;
                self.safe_triangle = None;
            }
        }
    }

    /// Records the pointer leaving a submenu parent row toward `submenu_rect`, arming the `180 ms`
    /// diagonal Safe Triangle lock.
    pub fn arm_safe_triangle(&mut self, pointer: [f32; 2], submenu_rect: [f32; 4], now_secs: f64) {
        self.last_clock_secs = now_secs;
        self.safe_triangle = Some(SubmenuSafeTriangle::new(pointer, submenu_rect, now_secs));
    }

    /// Starts the confirmation blink for a leaf item click.
    pub fn trigger_leaf_action(&mut self, action_id: impl Into<String>, reduce_motion: bool) {
        let id = action_id.into();
        self.last_action = Some(id.clone());
        self.confirm_flash = Some(MenuConfirmFlashState::start(id, reduce_motion));
    }

    /// Clears transient open submenu / hover / flash state when the popup menu closes.
    pub fn reset_transient(&mut self) {
        self.hovered_parent_id = None;
        self.hover_parent_since_secs = None;
        self.open_submenu_id = None;
        self.safe_triangle = None;
        self.confirm_flash = None;
    }

    /// Advances the `140 ms` submenu dwell timer and confirmation blink state machine.
    /// Returns `(keep_polling, completed_leaf_action)`.
    pub fn poll(&mut self, now_secs: f64) -> (bool, Option<String>) {
        self.last_clock_secs = now_secs;
        let mut active = false;
        let mut completed = None;

        if let (Some(pid), Some(since)) = (&self.hovered_parent_id, self.hover_parent_since_secs) {
            let elapsed_ms = ((now_secs - since).max(0.0) * 1000.0) as u64;
            if elapsed_ms >= SUBMENU_HOVER_OPEN_DELAY_MS {
                self.open_submenu_id = Some(pid.clone());
                self.hover_parent_since_secs = None;
            } else {
                active = true;
            }
        }

        if let Some(flash) = &mut self.confirm_flash {
            if let Some(action_id) = flash.advance(now_secs) {
                self.confirm_flash = None;
                self.open_submenu_id = None;
                self.safe_triangle = None;
                completed = Some(action_id);
            } else {
                active = true;
            }
        }

        (active, completed)
    }
}

/// Identifies which real `Pop-Up Button` inside a [`SaveDialogInstanceState`] is currently open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SaveDialogPopupKind {
    FileFormat,
    Location,
}

/// Per-instance isolated state for [`crate::overlays::MacSaveDialog`] (separating modal vs inline
/// specimen text edits, pop-up selections, and open popup menus cleanly by [`WidgetId`]).
#[derive(Clone, Debug)]
pub struct SaveDialogInstanceState {
    pub widget_id: WidgetId,
    pub filename: TextEdit,
    pub tags: TextEdit,
    pub format_idx: usize,
    pub location_idx: usize,
    pub open_popup: Option<SaveDialogPopupKind>,
    pub caret_blink: CaretBlinkState,
}

impl SaveDialogInstanceState {
    pub fn new(
        widget_id: impl Into<WidgetId>,
        filename: impl Into<String>,
        tags: impl Into<String>,
    ) -> Self {
        let fn_edit = TextEdit::new(filename.into());
        let tags_edit = TextEdit::new(tags.into());
        Self {
            widget_id: widget_id.into(),
            filename: fn_edit,
            tags: tags_edit,
            format_idx: 0,
            location_idx: 0,
            open_popup: None,
            caret_blink: CaretBlinkState::new(),
        }
    }

    #[inline]
    pub fn filename_id(&self) -> WidgetId {
        self.widget_id.child("filename")
    }

    #[inline]
    pub fn tags_id(&self) -> WidgetId {
        self.widget_id.child("tags")
    }

    #[inline]
    pub fn format_popup_id(&self) -> WidgetId {
        self.widget_id.child("format-popup")
    }

    #[inline]
    pub fn location_popup_id(&self) -> WidgetId {
        self.widget_id.child("location-popup")
    }

    /// Synchronizes both `TextEdit::focused` booleans strictly against the global [`FocusManager`].
    pub fn sync_focus(&mut self, focus: &FocusManager) {
        self.filename.focused = focus.is_focused(self.filename_id().as_str());
        self.tags.focused = focus.is_focused(self.tags_id().as_str());
    }

    pub fn toggle_popup(&mut self, kind: SaveDialogPopupKind) {
        self.open_popup = if self.open_popup == Some(kind) {
            None
        } else {
            Some(kind)
        };
    }

    pub fn close_popup(&mut self) -> bool {
        self.open_popup.take().is_some()
    }
}
