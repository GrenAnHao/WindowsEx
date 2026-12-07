// ---------------------------------------------------------------------------
// MenuBar Dual-Mode FSM (Click-Sticky vs Press-Drag-Release)
// ---------------------------------------------------------------------------

/// Threshold separating a quick click (`< 400ms` -> `OpenSticky`) from a long press/drag
/// (`>= 400ms` or dragged into PopoverWindow).
pub const MENU_CLICK_VS_DRAG_THRESHOLD_MS: u64 = 400;

/// States of [`MenuBarGestureFsm`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MenuBarGestureState {
    #[default]
    Closed,
    PressedInTitle {
        title_idx: usize,
        down_time_ms: u64,
    },
    DragSelecting {
        active_title_idx: usize,
        hovered_item_id: Option<String>,
    },
    OpenSticky {
        active_title_idx: usize,
    },
}

/// Input events processed by [`MenuBarGestureFsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarGestureEvent {
    PointerDownOnTitle {
        title_idx: usize,
        now_ms: u64,
    },
    PointerMove {
        inside_original_title: bool,
        over_title: Option<usize>,
        over_popover_item: Option<(String, bool)>,
    },
    PointerUp {
        now_ms: u64,
        inside_original_title: bool,
        over_popover_item: Option<(String, bool)>,
    },
    ClickOutside,
    Escape,
}

/// Deterministic side-effect action emitted by [`MenuBarGestureFsm::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarGestureAction {
    None,
    OpenMenu { title_idx: usize },
    SwitchMenu { title_idx: usize },
    UpdateHover { item_id: Option<String> },
    EnterSticky { title_idx: usize },
    ExecuteAndFlash { title_idx: usize, item_id: String },
    CancelClose,
}

/// Dual-mode MenuBar gesture FSM supporting both macOS sticky click-to-browse and
/// single-gesture press-drag-release menu selection.
#[derive(Debug, Clone)]
pub struct MenuBarGestureFsm {
    state: MenuBarGestureState,
    click_vs_drag_ms: u64,
}

impl Default for MenuBarGestureFsm {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuBarGestureFsm {
    pub const fn new() -> Self {
        Self {
            state: MenuBarGestureState::Closed,
            click_vs_drag_ms: MENU_CLICK_VS_DRAG_THRESHOLD_MS,
        }
    }

    pub const fn with_threshold_ms(click_vs_drag_ms: u64) -> Self {
        Self {
            state: MenuBarGestureState::Closed,
            click_vs_drag_ms,
        }
    }

    pub fn state(&self) -> &MenuBarGestureState {
        &self.state
    }

    pub fn reset(&mut self) {
        self.state = MenuBarGestureState::Closed;
    }

    pub fn handle(&mut self, event: MenuBarGestureEvent) -> MenuBarGestureAction {
        match event {
            MenuBarGestureEvent::ClickOutside | MenuBarGestureEvent::Escape => {
                if matches!(self.state, MenuBarGestureState::Closed) {
                    MenuBarGestureAction::None
                } else {
                    self.state = MenuBarGestureState::Closed;
                    MenuBarGestureAction::CancelClose
                }
            }
            MenuBarGestureEvent::PointerDownOnTitle { title_idx, now_ms } => {
                self.handle_pointer_down(title_idx, now_ms)
            }
            MenuBarGestureEvent::PointerMove {
                inside_original_title,
                over_title,
                over_popover_item,
            } => self.handle_pointer_move(inside_original_title, over_title, over_popover_item),
            MenuBarGestureEvent::PointerUp {
                now_ms,
                inside_original_title,
                over_popover_item,
            } => self.handle_pointer_up(now_ms, inside_original_title, over_popover_item),
        }
    }

    fn handle_pointer_down(&mut self, title_idx: usize, now_ms: u64) -> MenuBarGestureAction {
        match self.state {
            MenuBarGestureState::Closed => {
                self.state = MenuBarGestureState::PressedInTitle {
                    title_idx,
                    down_time_ms: now_ms,
                };
                MenuBarGestureAction::OpenMenu { title_idx }
            }
            MenuBarGestureState::OpenSticky { active_title_idx } => {
                if active_title_idx == title_idx {
                    self.state = MenuBarGestureState::Closed;
                    MenuBarGestureAction::CancelClose
                } else {
                    self.state = MenuBarGestureState::PressedInTitle {
                        title_idx,
                        down_time_ms: now_ms,
                    };
                    MenuBarGestureAction::SwitchMenu { title_idx }
                }
            }
            MenuBarGestureState::PressedInTitle { .. }
            | MenuBarGestureState::DragSelecting { .. } => {
                self.state = MenuBarGestureState::PressedInTitle {
                    title_idx,
                    down_time_ms: now_ms,
                };
                MenuBarGestureAction::SwitchMenu { title_idx }
            }
        }
    }

    fn handle_pointer_move(
        &mut self,
        inside_original_title: bool,
        over_title: Option<usize>,
        over_popover_item: Option<(String, bool)>,
    ) -> MenuBarGestureAction {
        let enabled_hover =
            over_popover_item.and_then(|(id, enabled)| if enabled { Some(id) } else { None });

        match self.state.clone() {
            MenuBarGestureState::Closed => MenuBarGestureAction::None,
            MenuBarGestureState::PressedInTitle {
                title_idx,
                down_time_ms: _,
            } => {
                if let Some(new_idx) = over_title
                    && new_idx != title_idx
                {
                    self.state = MenuBarGestureState::DragSelecting {
                        active_title_idx: new_idx,
                        hovered_item_id: None,
                    };
                    return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                }
                if enabled_hover.is_some() || !inside_original_title {
                    self.state = MenuBarGestureState::DragSelecting {
                        active_title_idx: title_idx,
                        hovered_item_id: enabled_hover.clone(),
                    };
                    return MenuBarGestureAction::UpdateHover {
                        item_id: enabled_hover,
                    };
                }
                MenuBarGestureAction::None
            }
            MenuBarGestureState::DragSelecting {
                active_title_idx,
                hovered_item_id,
            } => {
                if let Some(new_idx) = over_title
                    && new_idx != active_title_idx
                {
                    self.state = MenuBarGestureState::DragSelecting {
                        active_title_idx: new_idx,
                        hovered_item_id: None,
                    };
                    return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                }
                if hovered_item_id != enabled_hover {
                    self.state = MenuBarGestureState::DragSelecting {
                        active_title_idx,
                        hovered_item_id: enabled_hover.clone(),
                    };
                    return MenuBarGestureAction::UpdateHover {
                        item_id: enabled_hover,
                    };
                }
                MenuBarGestureAction::None
            }
            MenuBarGestureState::OpenSticky { active_title_idx } => {
                if let Some(new_idx) = over_title
                    && new_idx != active_title_idx
                {
                    self.state = MenuBarGestureState::OpenSticky {
                        active_title_idx: new_idx,
                    };
                    return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                }
                if over_title.is_none() {
                    return MenuBarGestureAction::UpdateHover {
                        item_id: enabled_hover,
                    };
                }
                MenuBarGestureAction::None
            }
        }
    }

    fn handle_pointer_up(
        &mut self,
        now_ms: u64,
        inside_original_title: bool,
        over_popover_item: Option<(String, bool)>,
    ) -> MenuBarGestureAction {
        match self.state.clone() {
            MenuBarGestureState::Closed => MenuBarGestureAction::None,
            MenuBarGestureState::PressedInTitle {
                title_idx,
                down_time_ms,
            } => {
                if let Some((item_id, true)) = over_popover_item {
                    self.state = MenuBarGestureState::Closed;
                    return MenuBarGestureAction::ExecuteAndFlash { title_idx, item_id };
                }
                if let Some((_, false)) = over_popover_item {
                    self.state = MenuBarGestureState::Closed;
                    return MenuBarGestureAction::CancelClose;
                }
                if inside_original_title
                    && now_ms.saturating_sub(down_time_ms) < self.click_vs_drag_ms
                {
                    self.state = MenuBarGestureState::OpenSticky {
                        active_title_idx: title_idx,
                    };
                    MenuBarGestureAction::EnterSticky { title_idx }
                } else {
                    self.state = MenuBarGestureState::Closed;
                    MenuBarGestureAction::CancelClose
                }
            }
            MenuBarGestureState::DragSelecting {
                active_title_idx,
                hovered_item_id: _,
            } => {
                self.state = MenuBarGestureState::Closed;
                if let Some((item_id, true)) = over_popover_item {
                    MenuBarGestureAction::ExecuteAndFlash {
                        title_idx: active_title_idx,
                        item_id,
                    }
                } else {
                    MenuBarGestureAction::CancelClose
                }
            }
            MenuBarGestureState::OpenSticky { active_title_idx } => {
                if let Some((item_id, true)) = over_popover_item {
                    self.state = MenuBarGestureState::Closed;
                    MenuBarGestureAction::ExecuteAndFlash {
                        title_idx: active_title_idx,
                        item_id,
                    }
                } else if let Some((_, false)) = over_popover_item {
                    // Clicking a disabled menu item in sticky mode keeps menu open or ignores command.
                    MenuBarGestureAction::None
                } else {
                    MenuBarGestureAction::None
                }
            }
        }
    }
}
