// ---------------------------------------------------------------------------
// MenuBar & Popover Toggle / Hover-to-Switch Transition Decisions
// ---------------------------------------------------------------------------

/// Grace window absorbing a click on a MenuBar item immediately after Hover-to-Switch.
pub const HOVER_SWITCH_CLICK_GRACE_MS: u64 = 350;

/// Pure toggle transition decision on `WM_LBUTTONDOWN` / context trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverToggleDecision {
    Open,
    ToggleOff,
    KeepOpenAfterHoverSwitch,
}

/// Evaluates whether pressing `incoming` while `active` is open should open/switch, toggle off,
/// or stay open immediately following a MenuBar Hover-to-Switch.
#[inline]
pub fn decide_toggle_transition<T: PartialEq>(
    active: Option<&T>,
    incoming: &T,
    hover_switch_elapsed_ms: Option<u64>,
) -> PopoverToggleDecision {
    if active == Some(incoming) {
        if hover_switch_elapsed_ms.is_some_and(|ms| ms <= HOVER_SWITCH_CLICK_GRACE_MS) {
            PopoverToggleDecision::KeepOpenAfterHoverSwitch
        } else {
            PopoverToggleDecision::ToggleOff
        }
    } else {
        PopoverToggleDecision::Open
    }
}

// ---------------------------------------------------------------------------
// Unified MenuBar & Popover Session FSM (Zero Hold-Time Thresholds)
// ---------------------------------------------------------------------------

/// Top MenuBar trigger group owning a popover surface.
///
/// `ControlCenter` and `NotificationCenter` (Clock) are strictly separate triggers: clicking the
/// Clock opens Notification Center (`Alt+Click` toggles Do Not Disturb) and never opens Control
/// Center.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuSessionTrigger {
    Apple,
    Window,
    Workspace,
    Network,
    Battery,
    ControlCenter,
    NotificationCenter,
}

/// Active interactive drag target inside an open popover (e.g., Control Center Volume slider).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DragTarget {
    VolumeSlider,
}

/// Where pointer release occurred inside or outside an active popover window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverReleaseHit {
    EnabledMenuItem { item_id: String },
    DisabledOrStaticArea,
    OutsideCard,
}

/// Explicit 4-state MenuBar & Popover session machine with zero millisecond hold thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuSessionState {
    #[default]
    Idle,
    OpeningPress {
        initial_trigger: MenuSessionTrigger,
        entered_popover: bool,
    },
    StickyOpen {
        active_trigger: MenuSessionTrigger,
    },
    ClosingPress,
}

/// Discrete input events processed by [`MenuSessionFsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSessionEvent {
    /// Left mouse button pressed over a MenuBar trigger capsule (`Apple`, `Window`, `Workspace`,
    /// or right-cluster `ControlCenter`).
    PressMenuBarTrigger { trigger: MenuSessionTrigger },
    /// Left mouse button pressed over non-trigger MenuBar space (e.g. plain Clock / empty bar).
    PressMenuBarNonTrigger,
    /// Pointer moved over MenuBar while button may be down (`OpeningPress`) or open (`StickyOpen`).
    MoveOverMenuBarTrigger { trigger: Option<MenuSessionTrigger> },
    /// Pointer entered the popover card region while holding during `OpeningPress`.
    EnterPopoverContent,
    /// Pointer released anywhere while a session may be active.
    ReleasePointer {
        on_menubar_trigger: Option<MenuSessionTrigger>,
        in_menubar: bool,
        popover_hit: Option<PopoverReleaseHit>,
    },
    /// Pointer captured for an active slider/control drag (`DragTarget::VolumeSlider`).
    BeginDrag { target: DragTarget },
    /// Pointer drag finished and capture released.
    EndDrag,
    /// Outside click / Alt-tab / Escape dismiss request from compositor guard or hotkey.
    DismissExternal,
}

/// Deterministic output emitted by [`MenuSessionFsm::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSessionAction {
    NoOp,
    OpenPopover { trigger: MenuSessionTrigger },
    SwitchPopover { trigger: MenuSessionTrigger },
    SettleSticky { trigger: MenuSessionTrigger },
    ExecuteMenuItem {
        trigger: MenuSessionTrigger,
        item_id: String,
    },
    ClosePopover,
}

/// Unified single-authority MenuBar popover state machine.
///
/// Guarantees:
/// - **Zero millisecond threshold**: holding `50ms`, `125ms`, `400ms`, or `1000ms` and releasing on
///   the trigger ALWAYS transitions cleanly to `StickyOpen`.
/// - **No click-through toggle race**: `PressMenuBarTrigger` opens on `WM_LBUTTONDOWN` and enters
///   `OpeningPress`; `ReleasePointer` settles into `StickyOpen` without re-toggling closed.
/// - **Re-clicking active trigger closes cleanly**: enters `ClosingPress` on down and resets to
///   `Idle` on release.
/// - **Outside-click dismiss guard only arms in `StickyOpen` when `active_drag.is_none()`**.
#[derive(Debug, Clone, Default)]
pub struct MenuSessionFsm {
    state: MenuSessionState,
    active_drag: Option<DragTarget>,
}

impl MenuSessionFsm {
    /// Creates a new `MenuSessionFsm` starting in [`MenuSessionState::Idle`].
    pub const fn new() -> Self {
        Self {
            state: MenuSessionState::Idle,
            active_drag: None,
        }
    }

    /// Returns the current 4-state session value.
    pub const fn state(&self) -> MenuSessionState {
        self.state
    }

    /// Returns the currently captured interactive drag target inside an open popover, if any.
    pub const fn active_drag(&self) -> Option<DragTarget> {
        self.active_drag
    }

    /// Returns the currently active MenuBar trigger when a session is open (`OpeningPress` or `StickyOpen`).
    pub const fn active_trigger(&self) -> Option<MenuSessionTrigger> {
        match self.state {
            MenuSessionState::OpeningPress {
                initial_trigger, ..
            } => Some(initial_trigger),
            MenuSessionState::StickyOpen { active_trigger } => Some(active_trigger),
            MenuSessionState::Idle | MenuSessionState::ClosingPress => None,
        }
    }

    /// Returns `true` when any popover session is open.
    pub const fn is_open(&self) -> bool {
        matches!(
            self.state,
            MenuSessionState::OpeningPress { .. } | MenuSessionState::StickyOpen { .. }
        )
    }

    /// Outside-click dismiss tracking is permitted ONLY while settled in `StickyOpen` with no active drag.
    pub const fn is_outside_dismiss_allowed(&self) -> bool {
        matches!(self.state, MenuSessionState::StickyOpen { .. }) && self.active_drag.is_none()
    }

    /// Resets the state machine unconditionally to `Idle`, emitting `ClosePopover` if a menu was open.
    pub fn force_close(&mut self) -> MenuSessionAction {
        self.active_drag = None;
        if self.is_open() {
            self.state = MenuSessionState::Idle;
            MenuSessionAction::ClosePopover
        } else {
            self.state = MenuSessionState::Idle;
            MenuSessionAction::NoOp
        }
    }

    /// Advances the 4-state session FSM deterministically with zero time/hold thresholds.
    pub fn handle(&mut self, event: MenuSessionEvent) -> MenuSessionAction {
        match event {
            MenuSessionEvent::BeginDrag { target } => {
                self.active_drag = Some(target);
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::EndDrag => {
                self.active_drag = None;
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::DismissExternal => {
                if self.is_outside_dismiss_allowed() {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ClosePopover
                } else {
                    MenuSessionAction::NoOp
                }
            }
            MenuSessionEvent::PressMenuBarTrigger { trigger } => self.handle_press_trigger(trigger),
            MenuSessionEvent::PressMenuBarNonTrigger => self.handle_press_non_trigger(),
            MenuSessionEvent::MoveOverMenuBarTrigger { trigger } => {
                self.handle_move_over_trigger(trigger)
            }
            MenuSessionEvent::EnterPopoverContent => {
                if let MenuSessionState::OpeningPress {
                    initial_trigger,
                    entered_popover: false,
                } = self.state
                {
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger,
                        entered_popover: true,
                    };
                }
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::ReleasePointer {
                on_menubar_trigger,
                in_menubar,
                popover_hit,
            } => self.handle_release_pointer(on_menubar_trigger, in_menubar, popover_hit),
        }
    }

    fn handle_press_trigger(&mut self, trigger: MenuSessionTrigger) -> MenuSessionAction {
        match self.state {
            MenuSessionState::Idle => {
                self.active_drag = None;
                self.state = MenuSessionState::OpeningPress {
                    initial_trigger: trigger,
                    entered_popover: false,
                };
                MenuSessionAction::OpenPopover { trigger }
            }
            MenuSessionState::StickyOpen { active_trigger } => {
                self.active_drag = None;
                if active_trigger == trigger {
                    self.state = MenuSessionState::ClosingPress;
                    MenuSessionAction::ClosePopover
                } else {
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger: trigger,
                        entered_popover: false,
                    };
                    MenuSessionAction::SwitchPopover { trigger }
                }
            }
            MenuSessionState::OpeningPress { .. } => {
                self.active_drag = None;
                self.state = MenuSessionState::OpeningPress {
                    initial_trigger: trigger,
                    entered_popover: false,
                };
                MenuSessionAction::SwitchPopover { trigger }
            }
            MenuSessionState::ClosingPress => MenuSessionAction::NoOp,
        }
    }

    fn handle_press_non_trigger(&mut self) -> MenuSessionAction {
        self.active_drag = None;
        match self.state {
            MenuSessionState::StickyOpen { .. } | MenuSessionState::OpeningPress { .. } => {
                self.state = MenuSessionState::ClosingPress;
                MenuSessionAction::ClosePopover
            }
            MenuSessionState::Idle | MenuSessionState::ClosingPress => MenuSessionAction::NoOp,
        }
    }

    fn handle_move_over_trigger(
        &mut self,
        trigger: Option<MenuSessionTrigger>,
    ) -> MenuSessionAction {
        if self.active_drag.is_some() {
            return MenuSessionAction::NoOp;
        }
        match self.state {
            MenuSessionState::OpeningPress {
                initial_trigger, ..
            } => {
                if let Some(t) = trigger
                    && t != initial_trigger
                {
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger: t,
                        entered_popover: false,
                    };
                    MenuSessionAction::SwitchPopover { trigger: t }
                } else {
                    MenuSessionAction::NoOp
                }
            }
            MenuSessionState::StickyOpen { active_trigger } => {
                if let Some(t) = trigger
                    && t != active_trigger
                {
                    self.state = MenuSessionState::StickyOpen { active_trigger: t };
                    MenuSessionAction::SwitchPopover { trigger: t }
                } else {
                    MenuSessionAction::NoOp
                }
            }
            MenuSessionState::Idle | MenuSessionState::ClosingPress => MenuSessionAction::NoOp,
        }
    }

    fn handle_release_with_active_drag(&mut self) -> MenuSessionAction {
        match self.state {
            MenuSessionState::OpeningPress {
                initial_trigger, ..
            } => {
                self.state = MenuSessionState::StickyOpen {
                    active_trigger: initial_trigger,
                };
                MenuSessionAction::SettleSticky {
                    trigger: initial_trigger,
                }
            }
            MenuSessionState::StickyOpen { active_trigger } => MenuSessionAction::SettleSticky {
                trigger: active_trigger,
            },
            MenuSessionState::Idle | MenuSessionState::ClosingPress => {
                self.state = MenuSessionState::Idle;
                MenuSessionAction::NoOp
            }
        }
    }

    fn handle_release_pointer(
        &mut self,
        on_menubar_trigger: Option<MenuSessionTrigger>,
        in_menubar: bool,
        popover_hit: Option<PopoverReleaseHit>,
    ) -> MenuSessionAction {
        if self.active_drag.take().is_some() {
            return self.handle_release_with_active_drag();
        }

        match self.state {
            MenuSessionState::Idle => MenuSessionAction::NoOp,
            MenuSessionState::ClosingPress => {
                self.state = MenuSessionState::Idle;
                MenuSessionAction::NoOp
            }
            MenuSessionState::OpeningPress {
                initial_trigger,
                entered_popover,
            } => {
                if let Some(t) = on_menubar_trigger {
                    self.state = MenuSessionState::StickyOpen { active_trigger: t };
                    MenuSessionAction::SettleSticky { trigger: t }
                } else if let Some(PopoverReleaseHit::EnabledMenuItem { item_id }) = popover_hit {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ExecuteMenuItem {
                        trigger: initial_trigger,
                        item_id,
                    }
                } else if matches!(popover_hit, Some(PopoverReleaseHit::DisabledOrStaticArea))
                    || (in_menubar && !entered_popover)
                {
                    self.state = MenuSessionState::StickyOpen {
                        active_trigger: initial_trigger,
                    };
                    MenuSessionAction::SettleSticky {
                        trigger: initial_trigger,
                    }
                } else {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ClosePopover
                }
            }
            MenuSessionState::StickyOpen { active_trigger } => {
                if let Some(PopoverReleaseHit::EnabledMenuItem { item_id }) = popover_hit {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ExecuteMenuItem {
                        trigger: active_trigger,
                        item_id,
                    }
                } else if in_menubar
                    || on_menubar_trigger.is_some()
                    || matches!(popover_hit, Some(PopoverReleaseHit::DisabledOrStaticArea))
                {
                    MenuSessionAction::SettleSticky {
                        trigger: active_trigger,
                    }
                } else if matches!(popover_hit, Some(PopoverReleaseHit::OutsideCard)) {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ClosePopover
                } else {
                    MenuSessionAction::NoOp
                }
            }
        }
    }
}
