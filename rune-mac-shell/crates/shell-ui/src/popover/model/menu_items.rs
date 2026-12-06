use std::sync::Arc;

/// Single entry inside a [`super::content::PopoverContent::Menu`] dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopoverMenuItem {
    Action {
        id: String,
        label: String,
        shortcut: Option<String>,
        checked: bool,
        destructive: bool,
        enabled: bool,
        alt_id: Option<String>,
        alt_label: Option<String>,
        alt_destructive: Option<bool>,
    },
    Submenu {
        id: String,
        label: String,
        items: Vec<PopoverMenuItem>,
        enabled: bool,
    },
    Header(String),
    Separator,
}

impl PopoverMenuItem {
    /// Creates an enabled standard menu action item.
    pub fn action(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Action {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            checked: false,
            destructive: false,
            enabled: true,
            alt_id: None,
            alt_label: None,
            alt_destructive: None,
        }
    }

    /// Creates an enabled cascading submenu trigger row owning child `items`.
    pub fn submenu(
        id: impl Into<String>,
        label: impl Into<String>,
        items: Vec<PopoverMenuItem>,
    ) -> Self {
        Self::Submenu {
            id: id.into(),
            label: label.into(),
            items,
            enabled: true,
        }
    }

    /// Sets the right-aligned muted keyboard shortcut hint on an [`Action`](Self::Action).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        if let Self::Action {
            shortcut: ref mut s,
            ..
        } = self
        {
            *s = Some(shortcut.into());
        }
        self
    }

    /// Sets the checkmark state on an [`Action`](Self::Action).
    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action {
            checked: ref mut c, ..
        } = self
        {
            *c = checked;
        }
        self
    }

    /// Marks an [`Action`](Self::Action) as destructive (tinted `#FF5F57`).
    pub fn destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            destructive: ref mut d,
            ..
        } = self
        {
            *d = destructive;
        }
        self
    }

    /// Sets whether an [`Action`](Self::Action) or [`Submenu`](Self::Submenu) item is enabled.
    pub fn enabled(mut self, enabled: bool) -> Self {
        match &mut self {
            Self::Action { enabled: e, .. } | Self::Submenu { enabled: e, .. } => *e = enabled,
            Self::Header(_) | Self::Separator => {}
        }
        self
    }

    /// Configures an `Option/Alt` alternate `(id, label)` for live modifier switching.
    pub fn alt(mut self, alt_id: impl Into<String>, alt_label: impl Into<String>) -> Self {
        if let Self::Action {
            alt_id: ref mut aid,
            alt_label: ref mut alabel,
            ..
        } = self
        {
            *aid = Some(alt_id.into());
            *alabel = Some(alt_label.into());
        }
        self
    }

    /// Overrides whether the `Option/Alt` alternate variant is rendered in destructive red.
    pub fn alt_destructive(mut self, destructive: bool) -> Self {
        if let Self::Action {
            alt_destructive: ref mut ad,
            ..
        } = self
        {
            *ad = Some(destructive);
        }
        self
    }

    /// Resolves the active action/submenu ID for `option_alt_held`.
    pub fn effective_id(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action { id, alt_id, .. } => Some(if option_alt_held {
                alt_id.as_deref().unwrap_or(id.as_str())
            } else {
                id.as_str()
            }),
            Self::Submenu { id, .. } => Some(id.as_str()),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves the active display label for `option_alt_held`.
    pub fn effective_label(&self, option_alt_held: bool) -> Option<&str> {
        match self {
            Self::Action {
                label, alt_label, ..
            } => Some(if option_alt_held {
                alt_label.as_deref().unwrap_or(label.as_str())
            } else {
                label.as_str()
            }),
            Self::Submenu { label, .. } => Some(label.as_str()),
            Self::Header(_) | Self::Separator => None,
        }
    }

    /// Resolves whether the item is destructive for `option_alt_held`.
    pub fn effective_destructive(&self, option_alt_held: bool) -> bool {
        match self {
            Self::Action {
                destructive,
                alt_destructive,
                ..
            } => {
                if option_alt_held {
                    alt_destructive.unwrap_or(*destructive)
                } else {
                    *destructive
                }
            }
            Self::Submenu { .. } | Self::Header(_) | Self::Separator => false,
        }
    }
}

/// Preferred horizontal expansion direction for cascading submenus inside [`super::content::PopoverContent::Menu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuSubmenuSide {
    #[default]
    Right,
    Left,
}

/// Card-local DIP layout geometry for a dropdown menu and its optional open cascading submenu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuSubmenuLayoutDip {
    pub parent_rect: [f32; 4],
    pub submenu_rect: Option<[f32; 4]>,
    pub bridge_rect: Option<[f32; 4]>,
    pub total_size: (f32, f32),
    pub trigger_row_y: f32,
    pub side: MenuSubmenuSide,
}

/// Hit-test result for a dropdown / context menu item in DIPs.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItemHit {
    pub index: usize,
    pub id: String,
    pub enabled: bool,
    pub destructive: bool,
    pub rect_dip: [f32; 4],
    pub is_submenu: bool,
    pub submenu_parent_index: Option<usize>,
}

/// Callback invoked whenever a cascading [`PopoverMenuItem::Submenu`] expands (`Some(idx)`) or
/// collapses (`None`) inside [`super::content::PopoverContent::Menu`].
pub type PopoverSubmenuChangedCallback = Arc<dyn Fn(Option<usize>) + Send + Sync>;

/// Active visual phase of a clicked menu item's macOS confirmation flash
/// (`45ms off -> 45ms on -> 100ms fadeout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuConfirmFlashPhase {
    Off,
    On,
    FadeOut,
}

#[derive(Clone, Debug)]
pub(crate) struct MenuConfirmFlash {
    pub action_id: String,
    /// Anchored lazily on the first `advance_confirm_flash(now_secs)` tick so clicking after
    /// an idle 0-FPS pause never skips the confirmation blink due to a stale `clock_now`.
    pub started_at: Option<f64>,
    pub phase: MenuConfirmFlashPhase,
}
