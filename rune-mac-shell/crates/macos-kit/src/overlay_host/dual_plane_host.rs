//! Window-level dual-plane Z-order overlay container ([`OverlayPlane`] + [`DualPlaneOverlayHost`]).

use rune::{El, Spring, Transition, el};

/// Key of the general topmost floating overlay sub-layer (`MacMenu`, `MacPopover`, `MacTooltip`,
/// `PopUpButton` menus) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const TOPMOST_GENERAL_HOST_KEY: &str = "macos-overlay-topmost-general";
/// Key of Channel A (`NotificationLane`) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const NOTIFICATION_LANE_HOST_KEY: &str = "macos-overlay-notification-lane";
/// Key of Channel B (`SystemHudSlot`) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const SYSTEM_HUD_SLOT_HOST_KEY: &str = "macos-overlay-system-hud-slot";

/// Strictly isolated Z-plane classification for [`DualPlaneOverlayHost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayPlane {
    /// **Plane A (`ContentModalLayer`)**: Clipped strictly to `y >= titlebar_height` so `MacSheet`
    /// slides out below the titlebar without EVER dimming the titlebar or traffic lights.
    ContentModalLayer,
    /// Window-level modal dialogs (`MacSaveDialog`, `MacAlert`) mounted below
    /// [`OverlayPlane::TopmostFloatingLayer`] so internal `PopUpButton` dropdowns float above them.
    DialogModalLayer,
    /// **Plane B (`TopmostFloatingLayer`)**: Full-window topmost layer ABOVE both `ContentModalLayer`
    /// and `DialogModalLayer`, hosting general floating overlays (`MacMenu`, `PopUpButton` menus,
    /// `MacPopover`, `MacTooltip`) plus two physically isolated transient channels:
    /// - **Channel A (`NotificationLane`)**: top-right independent stack (`macos-overlay-notification-lane`)
    /// - **Channel B (`SystemHudSlot`)**: bottom-center independent slot (`macos-overlay-system-hud-slot`)
    TopmostFloatingLayer,
}

/// Composes the window-level dual-plane overlay stack in deterministic Z-order:
/// 1. `ContentModalLayer` (`y >= titlebar_height`, clipped so titlebar & traffic lights stay bright)
/// 2. `DialogModalLayer` (`MacAlert`, `MacSaveDialog`)
/// 3. `TopmostFloatingLayer`, physically partitioned into three keyed sub-hosts:
///    - `macos-overlay-topmost-general` (Menus, Submenus, PopUp menus, Popovers, Tooltips)
///    - `macos-overlay-notification-lane` (Channel A: top-right Notifications)
///    - `macos-overlay-system-hud-slot` (Channel B: bottom-center System HUDs)
pub struct DualPlaneOverlayHost {
    titlebar_height: f32,
    time_scale: f32,
    content_modals: Vec<El>,
    dialog_modals: Vec<El>,
    topmost_floating: Vec<El>,
    notification_lane: Vec<El>,
    system_hud_slot: Vec<El>,
}

impl DualPlaneOverlayHost {
    pub fn new(titlebar_height: f32) -> Self {
        Self {
            titlebar_height: titlebar_height.max(0.0),
            time_scale: 1.0,
            content_modals: Vec::new(),
            dialog_modals: Vec::new(),
            topmost_floating: Vec::new(),
            notification_lane: Vec::new(),
            system_hud_slot: Vec::new(),
        }
    }

    pub fn time_scale(mut self, scale: f32) -> Self {
        if scale.is_finite() && scale >= 0.0 {
            self.time_scale = scale;
        }
        self
    }

    pub fn push(&mut self, plane: OverlayPlane, node: El) {
        match plane {
            OverlayPlane::ContentModalLayer => self.content_modals.push(node),
            OverlayPlane::DialogModalLayer => self.dialog_modals.push(node),
            OverlayPlane::TopmostFloatingLayer => self.topmost_floating.push(node),
        }
    }

    pub fn push_content_modal(&mut self, node: El) {
        self.content_modals.push(node);
    }

    pub fn push_dialog_modal(&mut self, node: El) {
        self.dialog_modals.push(node);
    }

    pub fn push_topmost(&mut self, node: El) {
        self.topmost_floating.push(node);
    }

    pub fn extend_topmost(&mut self, nodes: impl IntoIterator<Item = El>) {
        self.topmost_floating.extend(nodes);
    }

    /// Pushes a positioned notification element into Channel A (`NotificationLane`).
    pub fn push_notification(&mut self, node: El) {
        self.notification_lane.push(node);
    }

    /// Appends positioned notification elements into Channel A (`NotificationLane`).
    pub fn extend_notifications(&mut self, nodes: impl IntoIterator<Item = El>) {
        self.notification_lane.extend(nodes);
    }

    /// Pushes a positioned system HUD element into Channel B (`SystemHudSlot`).
    pub fn push_system_hud(&mut self, node: El) {
        self.system_hud_slot.push(node);
    }

    /// Appends positioned system HUD elements into Channel B (`SystemHudSlot`).
    pub fn extend_system_hud(&mut self, nodes: impl IntoIterator<Item = El>) {
        self.system_hud_slot.extend(nodes);
    }

    #[inline]
    pub fn notification_count(&self) -> usize {
        self.notification_lane.len()
    }

    #[inline]
    pub fn system_hud_count(&self) -> usize {
        self.system_hud_slot.len()
    }

    #[inline]
    pub fn total_count(&self) -> usize {
        self.content_modals.len()
            + self.dialog_modals.len()
            + self.topmost_floating.len()
            + self.notification_lane.len()
            + self.system_hud_slot.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.total_count() == 0
    }

    /// Clears all staged overlay nodes across all Z planes and transient lanes.
    pub fn clear(&mut self) {
        self.content_modals.clear();
        self.dialog_modals.clear();
        self.topmost_floating.clear();
        self.notification_lane.clear();
        self.system_hud_slot.clear();
    }

    /// Emits up to 3 layered host containers in strict Z-order to mount at window root.
    ///
    /// Every plane container and transient lane sub-host explicitly carries a stable key and opts
    /// out of Rune's default `300 ms` `Transition::opacity()` via
    /// `.transition(Transition::none()).motion(Spring::NONE)` so newly opened overlays NEVER
    /// inherit a `0.0` Frame-0 parent opacity ghost or share positional slots across channels!
    pub fn build_layers(self) -> Vec<El> {
        let mut out = Vec::with_capacity(3);
        if !self.content_modals.is_empty() {
            // Plane A: strictly confined to `y >= titlebar_height` so MacSheet & scrim NEVER dim
            // or clip the window titlebar or top-left traffic lights!
            out.push(
                el().key("macos-overlay-content-modal")
                    .pin(Some(0.0), Some(self.titlebar_height), Some(0.0), Some(0.0))
                    .clip_rounded(0.0)
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .time_scale(self.time_scale)
                    .children(self.content_modals),
            );
        }
        if !self.dialog_modals.is_empty() {
            out.push(
                el().key("macos-overlay-dialog-modal")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .time_scale(self.time_scale)
                    .children(self.dialog_modals),
            );
        }
        let has_topmost = !self.topmost_floating.is_empty()
            || !self.notification_lane.is_empty()
            || !self.system_hud_slot.is_empty();
        if has_topmost {
            // Plane B: strictly ABOVE DialogModalLayer & ContentModalLayer, with physically
            // isolated keyed sub-hosts so NotificationLane (top-right) and SystemHudSlot
            // (bottom-center) can NEVER reconcile onto each other's containers or coordinates.
            let mut lanes = Vec::with_capacity(3);
            if !self.topmost_floating.is_empty() {
                lanes.push(
                    el().key(TOPMOST_GENERAL_HOST_KEY)
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .transition(Transition::none())
                        .motion(Spring::NONE)
                        .children(self.topmost_floating),
                );
            }
            if !self.notification_lane.is_empty() {
                lanes.push(
                    el().key(NOTIFICATION_LANE_HOST_KEY)
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .transition(Transition::none())
                        .motion(Spring::NONE)
                        .children(self.notification_lane),
                );
            }
            if !self.system_hud_slot.is_empty() {
                lanes.push(
                    el().key(SYSTEM_HUD_SLOT_HOST_KEY)
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .transition(Transition::none())
                        .motion(Spring::NONE)
                        .children(self.system_hud_slot),
                );
            }
            out.push(
                el().key("macos-overlay-topmost-floating")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .transition(Transition::none())
                    .motion(Spring::NONE)
                    .time_scale(self.time_scale)
                    .children(lanes),
            );
        }
        out
    }
}
