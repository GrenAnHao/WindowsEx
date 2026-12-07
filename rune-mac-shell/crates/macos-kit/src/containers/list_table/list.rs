use rune::{Anim, Color, El, Icon, KeyEvent, Spring, TextStyle, Transition, Tx, col, el, icon, row, text};

use crate::overlay_host::FocusManager;
use crate::theme::MacTheme;
use crate::tokens::typography::{FONT_WEIGHT_MEDIUM, FONT_WEIGHT_SEMIBOLD, MacTextRole, MacTextStyleExt, MacTypography};

use super::header::{
    list_row_selection_colors, resolve_list_focus, row_bg_capsule, row_hover_capsule,
    table_row_text_style, table_zebra_row_color,
};
use super::models::{
    LIST_ROW_HEIGHT_COMPACT_DIP, LIST_ROW_HEIGHT_STANDARD_DIP, LIST_ROW_SELECTION_RADIUS_DIP,
    ListRowDensity, TABLE_HEADER_FIXED_H_DIP,
};

type Apply = Box<dyn FnOnce(El) -> El>;

/// Single-column item for [`MacList`].
pub struct MacListItem {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub icon: Option<&'static Icon>,
    pub trailing: Option<El>,
    pub selected: bool,
    pub disabled: bool,
    actions: Vec<Apply>,
}

impl MacListItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            icon: None,
            trailing: None,
            selected: false,
            disabled: false,
            actions: Vec::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press(f)));
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.actions.push(Box::new(move |e: El| e.on_press_tx(f)));
        self
    }
}

/// macOS 27.0.2 Single-Column List (`24/28 DIP` rows, `13pt Medium (510)` labels, `6 DIP`-inset
/// `6 DIP` continuous squircle selection capsules, and global [`FocusManager`] focus exclusivity).
pub struct MacList {
    key: Option<String>,
    title: Option<String>,
    items: Vec<MacListItem>,
    key_binder: Option<Apply>,
    alternating_rows: bool,
    window_active: bool,
    focused_override: Option<bool>,
    manager_focused_id: Option<Option<String>>,
    row_height: f32,
    selection_radius: f32,
}

impl Default for MacList {
    fn default() -> Self {
        Self::new()
    }
}

impl MacList {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            items: Vec::new(),
            key_binder: None,
            alternating_rows: false,
            window_active: true,
            focused_override: None,
            manager_focused_id: None,
            row_height: LIST_ROW_HEIGHT_STANDARD_DIP,
            selection_radius: LIST_ROW_SELECTION_RADIUS_DIP,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn item(mut self, item: MacListItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MacListItem>) -> Self {
        self.items.extend(items);
        self
    }

    pub fn alternating_rows(mut self, alternating: bool) -> Self {
        self.alternating_rows = alternating;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Explicitly marks whether this list owns active Responder Focus (`#007AFF` blue vs neutral gray).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused_override = Some(focused);
        self
    }

    /// Connects this list's key to the window-wide [`FocusManager`] for exclusive list focus.
    pub fn focus_manager(mut self, focus: &FocusManager) -> Self {
        self.manager_focused_id = Some(focus.focused().map(|id| id.as_str().to_owned()));
        self
    }

    /// Selects standardized compact (`24 DIP`) or standard (`28 DIP`) row height.
    pub fn row_density(mut self, density: ListRowDensity) -> Self {
        self.row_height = density.row_height_dip();
        self
    }

    /// Convenience setter toggling compact (`24 DIP`) vs standard (`28 DIP`) rows.
    pub fn compact(mut self, compact: bool) -> Self {
        self.row_height = if compact {
            LIST_ROW_HEIGHT_COMPACT_DIP
        } else {
            LIST_ROW_HEIGHT_STANDARD_DIP
        };
        self
    }

    /// Binds keyboard navigation directly on the focused list container.
    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_binder = Some(Box::new(move |e: El| e.on_key(f)));
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height.max(16.0);
        self
    }

    pub fn selection_radius(mut self, radius: f32) -> Self {
        self.selection_radius = radius.max(0.0);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let active_focused = resolve_list_focus(
            self.window_active,
            self.focused_override,
            self.manager_focused_id.as_ref(),
            self.key.as_deref(),
        );
        let mut root = col()
            .w_full()
            .py(4.0)
            .gap(1.0)
            .role("list")
            .focusable(true)
            .no_focus_ring();
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(kb) = self.key_binder {
            root = kb(root);
        }
        if let Some(title) = self.title {
            let hdr_style = TextStyle {
                weight: FONT_WEIGHT_SEMIBOLD,
                ..MacTypography::style(MacTextRole::Subheadline, false)
            };
            root = root.child(
                row()
                    .w_full()
                    .h(TABLE_HEADER_FIXED_H_DIP)
                    .px(16.0)
                    .center_y()
                    .child(text(title).font(hdr_style).color(palette.label_secondary)),
            );
        }

        for (idx, item) in self.items.into_iter().enumerate() {
            let (sel_fill, fg, detail_fg) =
                list_row_selection_colors(item.selected, active_focused, item.disabled, theme);
            let bg = if item.selected {
                sel_fill
            } else if self.alternating_rows && idx % 2 == 1 {
                table_zebra_row_color(theme)
            } else {
                Color::TRANSPARENT
            };

            let mut content = row()
                .w_full()
                .h(self.row_height)
                .px(16.0)
                .gap(6.0)
                .center_y();

            if let Some(ic) = item.icon {
                content = content.child(icon(ic, 13.0).color(fg).a11y_hidden());
            }
            content = content.child(
                text(item.label.clone())
                    .font(table_row_text_style(false))
                    .color(fg)
                    .truncate()
                    .grow(1.0)
                    .shrink(),
            );
            if let Some(detail) = item.detail {
                let detail_style = TextStyle {
                    weight: FONT_WEIGHT_MEDIUM,
                    ..MacTypography::style(MacTextRole::Subheadline, false)
                }
                .tabular_nums();
                content = content.child(text(detail).font(detail_style).color(detail_fg));
            }
            if let Some(trailing) = item.trailing {
                content = content.child(trailing);
            }

            let item_id = item.id;
            let interactive = !item.disabled && !item.actions.is_empty();
            let mut r = el()
                .key(item_id.clone())
                .role("listitem")
                .label(item.label)
                .w_full()
                .h(self.row_height);
            if bg.a > 0.0 {
                r = r.child(
                    row_bg_capsule(bg, self.selection_radius)
                        .key(format!("{item_id}-bg"))
                        .transition(Transition::none()),
                );
            }
            if interactive && !item.selected {
                r = r
                    .hover_group()
                    .hover_motion(Anim::INSTANT, Anim::INSTANT)
                    .child(
                        row_hover_capsule(self.selection_radius, theme)
                            .key(format!("{item_id}-hover"))
                            .transition(Transition::none()),
                    );
            }
            r = r.child(
                content
                    .key(format!("{item_id}-cells"))
                    .transition(Transition::none())
                    .motion(Spring::NONE),
            );

            if interactive {
                r = r.hit();
                for act in item.actions {
                    r = act(r);
                }
            }
            root = root.child(r);
        }
        root
    }
}
