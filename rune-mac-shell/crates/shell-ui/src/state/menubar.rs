use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::Live;

use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, MENUBAR_INACTIVE_FOREGROUND_ALPHA, SPRING_MENUBAR_FOCUS,
    SPRING_MENUBAR_POLARITY, SPRING_TRAY_EXPAND, SPRING_TRAY_REORDER, set_live2_with_motion,
    set_live_with_motion,
};
use crate::motion_config::MotionConfig;
use crate::tokens::{
    MENUBAR_HEIGHT_DIP, MENUBAR_LEFT_CLUSTER_MIN_W_DIP, MENUBAR_RIGHT_GUTTER_DIP,
    MENUBAR_SAFE_MARGIN_X_DIP, MENUBAR_STATUS_CLUSTER_W_DIP,
    MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP, MENUBAR_TRAY_CHEVRON_GAP_DIP,
    MENUBAR_TRAY_CHEVRON_W_DIP, MENUBAR_TRAY_COLLAPSED_MAX, MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP,
    MENUBAR_TRAY_ITEM_GAP_DIP, MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP,
};
use crate::tray_strip::{
    PendingTrayPress, TrayDragPhase, TrayDragSession, TrayPointerUpOutcome, TrayReorderCommit,
    TrayTooltipCommand, TrayTooltipFsm, TrayZone, build_tray_reorder_commit,
    compute_dual_zone_tray_geometry, compute_dual_zone_tray_geometry_ex,
    compute_tray_drag_preview_layout, compute_tray_drag_target, should_activate_tray_drag,
};

use super::common::next_light_wallpaper_top_for_luma;
use super::tray::{
    MenuBarPopoverTrigger, MenuBarTriggerKind, TrayClickEvent, TrayIconViewItem, VolumeHudState,
};

/// Legacy callback invoked for MenuBar actions (shell menu, volume, clock).
pub type MenuActionCallback = Arc<dyn Fn() + Send + Sync>;
/// Callback invoked when a MenuBar trigger opens or toggles a popover.
pub type PopoverTriggerCallback = Arc<dyn Fn(MenuBarPopoverTrigger) + Send + Sync>;
/// Callback invoked when a live System Tray icon is clicked, double-clicked, or right-clicked.
pub type TrayClickCallback = Arc<dyn Fn(&str, TrayClickEvent) + Send + Sync>;
/// Callback invoked when the pointer enters or leaves a live System Tray icon.
/// `Some((tray_id, tooltip, anchor_x_dip))` on enter, `None` on leave.
pub type TrayHoverCallback = Arc<dyn Fn(Option<(&str, &str, f32)>) + Send + Sync>;
/// Callback invoked immediately on live pointer entry/motion (`Some((tray_id, anchor_x_dip))`)
/// and tray-zone exit (`None`) so native `WM_MOUSEMOVE` streams reach third-party tray apps
/// without waiting for tooltip dwell.
pub type TrayPointerMoveCallback = Arc<dyn Fn(Option<(&str, f32)>) + Send + Sync>;
/// Callback invoked when the user scrolls the mouse wheel over the MenuBar volume control (`±4`).
pub type VolumeScrollCallback = Arc<dyn Fn(i8) + Send + Sync>;

/// Layout rect callback for MenuBar tray items (`Some(id)`) and overflow chevron (`None`),
/// reporting MenuBar-local logical DIP `[x, y, w, h]`.
pub type TrayRectCallback = Arc<dyn Fn(Option<&str>, [f32; 4]) + Send + Sync>;
/// Callback invoked on pointer-up when a tray drag reorders items or crosses the `│` divider.
pub type TrayReorderCallback = Arc<dyn Fn(&TrayReorderCommit) + Send + Sync>;
/// Callback invoked when the user explicitly toggles the tray strip expand/collapse button.
pub type TrayExpandCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked when tray drag activates (`true` -> engage `SetCapture`) or ends/cancels (`false`).
pub type TrayDragCaptureCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked when the built-in tray tooltip must be hard-hidden in `0 ms` on the current
/// frame (cross-icon slide, external popup/menu preemption, or mouse button down), bypassing any
/// close fade-out animation.
pub type TrayTooltipHardHideCallback = Arc<dyn Fn() + Send + Sync>;

/// Action callbacks fired by [`menubar_view`](crate::menubar_view).
#[derive(Clone, Default)]
pub struct MenuBarCallbacks {
    /// Phase 2 unified popover trigger callback carrying exact `anchor_x_dip`.
    pub on_popover_trigger: Option<PopoverTriggerCallback>,
    /// macOS Hover-to-Switch callback fired when hovering a different MenuBar trigger while a
    /// MenuBar menu or Control Center popover is already open.
    pub on_popover_hover: Option<PopoverTriggerCallback>,
    /// Phase 2 System Tray click / double-click / right-click forwarding callback.
    pub on_tray_click: Option<TrayClickCallback>,
    /// System Tray hover callback (`Some((id, tooltip, anchor_x_dip))` on dwell expiry, `None` on
    /// normal zone-exit hide) driving lightweight built-in tooltip bubbles.
    pub on_tray_hover: Option<TrayHoverCallback>,
    /// Optional `0 ms` hard-hide callback for built-in tray tooltips (invoked on cross-icon slide,
    /// mouse button press, or external flyout preemption). When unset, falls back to
    /// `on_tray_hover(None)` so existing callers/tests still observe dismissal.
    pub on_tray_tooltip_hard_hide: Option<TrayTooltipHardHideCallback>,
    /// Live System Tray pointer entry/motion (`Some((id, anchor_x_dip))`) and zone-leave (`None`)
    /// callback driving immediate throttled `WM_MOUSEMOVE` streams for custom app hover flyouts.
    pub on_tray_pointer_move: Option<TrayPointerMoveCallback>,
    /// Layout rect callback for live tray icons (`Some(id)`) and chevron (`None`), in MenuBar DIPs.
    pub on_tray_rect: Option<TrayRectCallback>,
    /// Callback invoked on drag drop when tray icon order or `Collapsible <-> Pinned` zone changes.
    pub on_tray_reorder: Option<TrayReorderCallback>,
    /// Callback invoked when the user explicitly toggles the tray strip expand/collapse state.
    pub on_tray_expand_changed: Option<TrayExpandCallback>,
    /// Callback invoked when tray pointer movement crosses `4.0 DIP` (`true` -> acquire capture)
    /// or finishes/cancels (`false` -> release capture).
    pub on_tray_drag_capture_changed: Option<TrayDragCaptureCallback>,
    /// Phase 2 mouse-wheel scroll callback on the volume indicator (`+4` or `-4`).
    pub on_volume_scroll: Option<VolumeScrollCallback>,
    /// Callback fired when `Alt + Click` on the MenuBar Clock toggles Do Not Disturb.
    pub on_clock_alt_click: Option<MenuActionCallback>,
    /// Callback fired when Do Not Disturb state toggles from MenuBar Clock.
    pub on_toggle_dnd: Option<MenuActionCallback>,
    /// Callback fired when hovering (`Some((tooltip, anchor_x_dip))`) or leaving (`None`)
    /// the MenuBar external Network status icon while no MenuBar popover is open.
    pub on_network_hover: Option<NetworkHoverCallback>,
    /// Legacy Phase 1 callback fired on Apple/Shell menu press (if set).
    pub on_shell_menu_click: Option<MenuActionCallback>,
    /// Legacy Phase 1 callback fired on volume press (if set).
    pub on_volume_click: Option<MenuActionCallback>,
    /// Legacy Phase 1 callback fired on clock press (if set).
    pub on_clock_click: Option<MenuActionCallback>,
}

/// Callback fired when the pointer hovers (`Some((summary_tooltip, anchor_x_dip))`) or leaves
/// (`None`) the MenuBar external Network status icon while idle.
pub type NetworkHoverCallback = Arc<dyn Fn(Option<(&str, f32)>) + Send + Sync>;

/// Cached layout-measured horizontal anchor centers for MenuBar popover triggers (in DIPs).
#[derive(Clone, Copy, Debug)]
pub struct MenuBarTriggerAnchors {
    pub apple_x: f32,
    pub window_x: f32,
    pub workspace_x: f32,
    pub volume_x: f32,
    pub mem_x: f32,
    pub network_x: f32,
    pub control_center_x: f32,
    pub clock_x: f32,
}

impl Default for MenuBarTriggerAnchors {
    fn default() -> Self {
        Self {
            apple_x: 20.0,
            window_x: 132.0,
            workspace_x: 204.0,
            volume_x: 1120.0,
            mem_x: 1190.0,
            network_x: 1218.0,
            control_center_x: 1248.0,
            clock_x: 1360.0,
        }
    }
}

/// MenuBar backdrop presentation mode matching macOS Tahoe transparent wallpaper mode vs.
/// classic frosted bar when maximized windows touch the top strip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuBarBackdropMode {
    #[default]
    TahoeTransparent,
    FrostedBar,
}

/// Top MenuBar dual-stack network status icon state.
///
/// Priority order:
/// 1. Wi-Fi connected -> signal-bar Wi-Fi arcs (`Wifi { bars: 1..=3 }`)
/// 2. Wired Ethernet connected (and Wi-Fi not connected) -> Ethernet RJ45 jack (`Ethernet`)
/// 3. Neither connected -> disconnected/slashed indicator (`Disconnected`)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuBarNetworkIconState {
    Wifi { bars: u8 },
    Ethernet,
    #[default]
    Disconnected,
}

/// Pure resolver mapping independent Wi-Fi and Wired Ethernet connectivity into the top MenuBar
/// dual-stack network icon state.
#[inline]
pub fn resolve_menubar_network_icon(
    wifi_connected: bool,
    wifi_signal_bars: Option<u8>,
    ethernet_connected: bool,
) -> MenuBarNetworkIconState {
    if wifi_connected {
        MenuBarNetworkIconState::Wifi {
            bars: wifi_signal_bars.unwrap_or(3).clamp(1, 3),
        }
    } else if ethernet_connected {
        MenuBarNetworkIconState::Ethernet
    } else {
        MenuBarNetworkIconState::Disconnected
    }
}

/// State rendered by the top macOS-style MenuBar (`28 DIPs` height).
#[derive(Clone)]
pub struct MenuBarState {
    /// Target Win32 monitor handle (`HMONITOR as isize`) rendered by this MenuBar instance (`0` = default/test).
    pub monitor_id: isize,
    /// `true` when this MenuBar is on the actively focused display (`1.0` contrast),
    /// `false` when an unfocused secondary display dims foreground elements to `0.55`.
    pub is_active_monitor: bool,
    pub active_app_name: String,
    pub active_window_title: String,
    pub active_trigger: Option<MenuBarTriggerKind>,
    pub tray_items: Vec<TrayIconViewItem>,
    pub tray_expanded: bool,
    pub volume_percent: u8,
    pub is_muted: bool,
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub memory_percent: u8,
    /// Dual-stack network icon rendered in the MenuBar right status cluster
    /// (`Wifi { bars }` > `Ethernet` RJ45 > `Disconnected`).
    pub network_icon: MenuBarNetworkIconState,
    /// Concise live network status label shown in the MenuBar hover focus tooltip bubble
    /// (e.g., `"无线网络：Studio-5G"`, `"有线网络：已连接 · 2.5 Gbps"`, `"网络：未连接"`).
    pub network_tooltip: String,
    pub clock_text: String,
    pub dark: bool,
    pub backdrop_mode: MenuBarBackdropMode,
    /// When `true`, the top desktop wallpaper strip behind a `TahoeTransparent` MenuBar is bright
    /// (`luma > 0.56` with hysteresis), automatically switching MenuBar text/icons to dark ink.
    pub light_wallpaper_top: bool,
    pub locale: UiLocale,
    /// When `true`, renders the monochrome crescent moon left of the clock string.
    pub do_not_disturb: bool,
    /// Disables spatial motion on MenuBar transitions when `true`.
    pub reduce_motion: bool,
    /// Collapses `TahoeTransparent` and frosted blur to a high-contrast solid MenuBar when `true`.
    pub reduce_transparency: bool,
    /// Mirrors live `VK_MENU` (`Alt`/`Option`) modifier state for `Alt+Click` Clock DND toggle.
    pub option_alt_held: bool,
    /// 3-tier typed motion configuration.
    pub motion_config: MotionConfig,
    /// Tahoe mini Volume HUD visibility.
    pub volume_hud_visible: bool,
    /// Tahoe mini Volume HUD percentage (`0..=100`).
    pub volume_hud_level: u8,
    /// Tahoe mini Volume HUD mute flag.
    pub volume_hud_muted: bool,
    /// Monotonic deadline timestamp (ms) when the Tahoe Volume HUD hold phase ends.
    pub volume_hud_deadline_ms: u64,
    /// Current opacity (`0.0..=1.0`) of the Tahoe Volume HUD.
    pub volume_hud_opacity: f32,
    /// Cached logical width of the MenuBar window in DIPs (updated via `on_layout` on `menubar-root`
    /// so expanded System Tray icons never overflow or crush left-side MenuBar items).
    pub window_width_dip: f32,
    /// Animated fullscreen slide offset (`[0.0, -MENUBAR_HEIGHT_DIP]` when hidden, `[0.0, 0.0]` when visible).
    pub fullscreen_offset: Live<[f32; 2]>,
    /// Animated fullscreen fade opacity (`0.0` when hidden, `1.0` when visible).
    pub fullscreen_opacity: Live<f32>,
    /// Layout-measured horizontal anchor centers (`anchor_x_dip`) for live System Tray icons.
    pub tray_anchors: HashMap<String, f32>,
    /// Layout-measured MenuBar-local DIP rects (`[x, y, w, h]`) for live System Tray icons.
    pub tray_rects: HashMap<String, [f32; 4]>,
    /// Layout-measured MenuBar-local DIP rect for the System Tray collapse/expand chevron.
    pub tray_chevron_rect: Option<[f32; 4]>,
    /// Layout-measured MenuBar-local DIP rect for the entire System Tray strip container.
    pub tray_strip_rect: Option<[f32; 4]>,
    /// When `true`, `tray_items` uses explicit dual-zone partitioning (`!is_promoted` = Collapsible,
    /// `is_promoted` = Pinned, allowing either zone to legitimately have `0` items).
    pub tray_zones_explicit: bool,
    /// Active press / `4.0 DIP` drag-reorder disambiguation state machine for the System Tray strip.
    pub tray_drag: TrayDragPhase,
    /// Per-icon right-edge-relative X displacement springs (`SPRING_TRAY_REORDER`) during drag.
    pub tray_slot_springs: HashMap<String, AnalyticSpring1D>,
    /// Vertical `│` divider right-edge-relative X displacement spring (`SPRING_TRAY_REORDER`) during drag.
    pub tray_divider_spring: Option<AnalyticSpring1D>,
    /// Animated unit progress (`0.0` collapsed -> `1.0` expanded) for the System Tray strip.
    pub tray_anim: AnalyticSpring1D,
    /// True while an explicit toggle or snapshot override drives `tray_anim`.
    pub tray_anim_armed: bool,
    /// Animated unit progress (`0.0` hidden -> `1.0` peeking) for collapsed Auto-Peek of blinking
    /// `Collapsible` tray icons between `[ ‹ ]` and `│`.
    pub tray_peek_anim: AnalyticSpring1D,
    /// True while an Auto-Peek reveal or retraction spring is actively in flight.
    pub tray_peek_anim_armed: bool,
    /// Last active auto-peeking collapsible icon IDs retained solely while `tray_peek_anim`
    /// smoothly retracts (`1.0 -> 0.0`) back into `[ ‹ ]` (never mutates persistent zone).
    pub tray_peek_last_ids: Vec<String>,
    /// Smoothly animated top-strip light-wallpaper polarity blend (`0.0` dark bg -> `1.0` light bg).
    pub light_wallpaper_blend: AnalyticSpring1D,
    /// True while an explicit wallpaper polarity flip is animating across `SPRING_MENUBAR_POLARITY`.
    pub light_wallpaper_blend_armed: bool,
    /// Smoothly animated active-monitor foreground opacity (`1.0` active <-> `0.55` inactive).
    pub focus_alpha_spring: AnalyticSpring1D,
    /// True while a focus transition between monitors is animating across `SPRING_MENUBAR_FOCUS`.
    pub focus_alpha_armed: bool,
    /// Hover dwell / adjacent-switch / preemption state machine for System Tray tooltips.
    pub tray_tooltip: TrayTooltipFsm,
    /// Tray icon IDs known to open custom hover flyouts (synced from `shell-app` without Win32
    /// type coupling), extending built-in fallback tooltip dwell to `750ms`.
    pub known_custom_flyout_ids: HashSet<String>,
    /// Last logical clock timestamp observed by `menubar_poll` (seconds).
    pub last_tray_poll_now: Option<f64>,
    pub callbacks: MenuBarCallbacks,
    pub anchors: MenuBarTriggerAnchors,
    /// Layout-measured local DIP rect (`[x, y, width, height]`) of the Clock button.
    pub clock_rect_dip: [f32; 4],
}

impl MenuBarState {
    /// Returns the currently hovered System Tray icon id, if any.
    #[inline]
    pub fn hovered_tray_id(&self) -> Option<&str> {
        self.tray_tooltip.hovered()
    }

    /// Replaces the set of tray icon IDs known to render custom hover flyouts (`750ms` fallback
    /// tooltip dwell), allowing `shell-app` to sync adaptive detection without Win32 types.
    pub fn set_known_custom_flyout_ids(&mut self, ids: HashSet<String>) {
        self.known_custom_flyout_ids = ids;
    }

    /// Marks or unmarks a single tray icon ID as having a known custom hover flyout.
    pub fn mark_known_custom_flyout_id(&mut self, id: impl Into<String>, known: bool) {
        let id = id.into();
        if known {
            self.known_custom_flyout_ids.insert(id);
        } else {
            self.known_custom_flyout_ids.remove(&id);
        }
    }

    /// Returns `true` if `id` is currently known to open a custom hover flyout.
    #[inline]
    pub fn is_known_custom_flyout_id(&self, id: &str) -> bool {
        self.known_custom_flyout_ids.contains(id)
    }

    /// Preempts and locks out the built-in tray tooltip for the remainder of the current hover
    /// cycle, immediately emitting a `0 ms` hard-hide if a tooltip is currently shown.
    pub fn suppress_current_tray_tooltip_hover(&mut self) -> bool {
        if let Some(cmd) = self.tray_tooltip.suppress_current_hover() {
            self.emit_tray_tooltip_hide_command(cmd);
            true
        } else {
            false
        }
    }

    /// Handles a mouse button press (left/right/middle) over the tray area: immediately hard-hides
    /// any visible built-in tooltip and locks out the current hover cycle.
    pub fn on_tray_mouse_button_down(&mut self) -> bool {
        if let Some(cmd) = self.tray_tooltip.on_mouse_button_down() {
            self.emit_tray_tooltip_hide_command(cmd);
            true
        } else {
            false
        }
    }

    /// Dispatches a `Hide` or `HardHide` command from [`TrayTooltipFsm`] to `MenuBarCallbacks`.
    pub(crate) fn emit_tray_tooltip_hide_command(&self, cmd: TrayTooltipCommand) {
        match cmd {
            TrayTooltipCommand::HardHide => {
                if let Some(ref cb) = self.callbacks.on_tray_tooltip_hard_hide {
                    cb();
                } else if let Some(ref cb) = self.callbacks.on_tray_hover {
                    cb(None);
                }
            }
            TrayTooltipCommand::Hide => {
                if let Some(ref cb) = self.callbacks.on_tray_hover {
                    cb(None);
                }
            }
            TrayTooltipCommand::Show { .. } => {}
        }
    }

    /// Returns the normalized `[0.0, 1.0]` System Tray expand/collapse animation progress.
    #[inline]
    pub fn tray_expand_progress(&self) -> f32 {
        if self.tray_anim_armed {
            self.tray_anim.pos.clamp(0.0, 1.0)
        } else if self.tray_expanded {
            1.0
        } else {
            0.0
        }
    }

    /// Returns `true` while the System Tray expand/collapse spring animation is in flight.
    #[inline]
    pub fn tray_animating(&self) -> bool {
        self.tray_anim_armed && !self.tray_anim.settled
    }

    /// Returns the IDs of `Collapsible` tray icons that currently have `is_blinking == true`,
    /// preserving their original left-to-right display order without mutating persistent zones.
    pub fn active_blinking_collapsible_ids(&self, max_capacity: usize) -> Vec<String> {
        let (collapsible, _) = self.partitioned_tray_items(max_capacity);
        collapsible
            .into_iter()
            .filter(|item| item.is_blinking)
            .map(|item| item.id.clone())
            .collect()
    }

    /// Returns the normalized `[0.0, 1.0]` collapsed Auto-Peek animation progress (`0.0` when
    /// full expand/drag is active or no collapsible icon is blinking/retracting).
    #[inline]
    pub fn tray_peek_progress(&self) -> f32 {
        if self.tray_expanded || self.tray_expand_progress() > 0.0 || self.is_tray_dragging() {
            0.0
        } else if self.tray_peek_anim_armed {
            self.tray_peek_anim.pos.clamp(0.0, 1.0)
        } else {
            let cap = self.tray_capacity();
            let has_blinking = self
                .partitioned_tray_items(cap)
                .0
                .iter()
                .any(|item| item.is_blinking);
            if has_blinking { 1.0 } else { 0.0 }
        }
    }

    /// Returns `true` while the collapsed Auto-Peek reveal/retraction spring is in flight.
    #[inline]
    pub fn tray_peek_animating(&self) -> bool {
        !self.tray_expanded
            && !self.tray_animating()
            && !self.is_tray_dragging()
            && self.tray_peek_anim_armed
            && !self.tray_peek_anim.settled
    }

    /// Returns `true` when at least one `Collapsible` tray icon is currently projected into the
    /// collapsed strip via Auto-Peek (either actively blinking or smoothly retracting).
    #[inline]
    pub fn tray_has_auto_peek(&self) -> bool {
        self.tray_peek_progress() > 0.0
    }

    /// Selects the subset of `collapsible` items currently projected into the collapsed strip via
    /// Auto-Peek (active `is_blinking == true` items, or retracting `tray_peek_last_ids` while
    /// `tray_peek_anim` glides `1.0 -> 0.0`), preserving left-to-right order and never mutating
    /// `is_promoted`.
    pub fn tray_auto_peek_items<'a>(
        &'a self,
        collapsible: &[&'a TrayIconViewItem],
    ) -> Vec<&'a TrayIconViewItem> {
        let active: Vec<&'a TrayIconViewItem> = collapsible
            .iter()
            .copied()
            .filter(|item| item.is_blinking)
            .collect();
        if !active.is_empty() {
            return active;
        }
        if self.tray_peek_anim_armed && self.tray_peek_anim.pos > 1e-4 {
            return collapsible
                .iter()
                .copied()
                .filter(|item| self.tray_peek_last_ids.iter().any(|id| id == &item.id))
                .collect();
        }
        Vec::new()
    }

    /// Updates `tray_peek_anim` and `tray_peek_last_ids` after tray item or blink-state changes
    /// while preserving mid-flight spring velocity (or snapping immediately under `reduce_motion`).
    fn reconcile_tray_auto_peek_from(&mut self, prev_progress: f32, prev_ids: Vec<String>) {
        let cap = self.tray_capacity();
        let (collapsible, _) = self.partitioned_tray_items(cap);
        let active_ids: Vec<String> = collapsible
            .iter()
            .filter(|item| item.is_blinking)
            .map(|item| item.id.clone())
            .collect();
        let collapsible_id_set: HashSet<&str> =
            collapsible.iter().map(|item| item.id.as_str()).collect();

        if !active_ids.is_empty() {
            self.tray_peek_last_ids = active_ids.clone();
        } else {
            let mut retracting: Vec<String> = prev_ids
                .into_iter()
                .filter(|id| collapsible_id_set.contains(id.as_str()))
                .collect();
            if retracting.is_empty() {
                retracting = self
                    .tray_peek_last_ids
                    .iter()
                    .filter(|id| collapsible_id_set.contains(id.as_str()))
                    .cloned()
                    .collect();
            }
            self.tray_peek_last_ids = retracting;
        }

        if self.tray_expanded || self.tray_expand_progress() > 0.0 || self.is_tray_dragging() {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
            return;
        }

        let target = if !active_ids.is_empty() { 1.0 } else { 0.0 };
        if target == 0.0 && self.tray_peek_last_ids.is_empty() {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
            return;
        }

        if self.reduce_motion {
            self.tray_peek_anim.snap(target);
            self.tray_peek_anim_armed = false;
            if target <= 0.0 {
                self.tray_peek_last_ids.clear();
            }
            return;
        }

        if self.tray_peek_anim_armed {
            // Preserve instantaneous spring velocity on mid-flight target reversals.
            if (self.tray_peek_anim.target - target).abs() > 1e-4 {
                self.tray_peek_anim.retarget(target);
            }
        } else if (prev_progress - target).abs() > 1e-4 {
            self.tray_peek_anim.snap(prev_progress);
            self.tray_peek_anim_armed = true;
            self.tray_peek_anim.retarget(target);
        } else {
            self.tray_peek_anim.snap(target);
        }
    }

    /// Sets `is_blinking` for tray item `id` without mutating persistent zone ownership and arms
    /// collapsed Auto-Peek reveal/retraction smoothly (or snaps immediately under `reduce_motion`).
    pub fn set_tray_item_blinking(&mut self, id: &str, blinking: bool) -> bool {
        let prev_progress = self.tray_peek_progress();
        let prev_ids = self.active_blinking_collapsible_ids(self.tray_capacity());
        let mut updated = false;
        for item in &mut self.tray_items {
            if item.id == id && item.is_blinking != blinking {
                item.is_blinking = blinking;
                updated = true;
            }
        }
        if updated {
            self.reconcile_tray_auto_peek_from(prev_progress, prev_ids);
            self.prune_stale_tray_geometry();
        }
        updated
    }

    /// Immediately clears `is_blinking = false` for tray item `id` (e.g. on user left/right click)
    /// and retracts Auto-Peek smoothly if no other collapsible icons remain blinking.
    pub fn clear_tray_item_blinking(&mut self, id: &str) -> bool {
        self.set_tray_item_blinking(id, false)
    }

    /// Returns `true` when an active (`>= 4.0 DIP`) System Tray drag-reorder session is in flight.
    #[inline]
    pub fn is_tray_dragging(&self) -> bool {
        matches!(self.tray_drag, TrayDragPhase::Active(_))
    }

    /// Returns `true` when either a pending press (`< 4.0 DIP`) or active drag session is active.
    #[inline]
    pub fn is_tray_press_or_drag_active(&self) -> bool {
        !matches!(self.tray_drag, TrayDragPhase::Idle)
    }

    /// Returns `true` if `id` is currently the actively dragged tray icon.
    #[inline]
    pub fn is_tray_item_dragged(&self, id: &str) -> bool {
        matches!(&self.tray_drag, TrayDragPhase::Active(sess) if sess.id == id)
    }

    /// Returns `true` while any sibling icon or `│` divider displacement spring is still moving.
    #[inline]
    pub fn tray_reorder_animating(&self) -> bool {
        self.tray_slot_springs.values().any(|s| !s.settled)
            || self.tray_divider_spring.is_some_and(|s| !s.settled)
    }

    /// Physical last-resort capacity for a MenuBar width (DIPs).
    ///
    /// There is **no count-based truncation**: every live tray icon is laid out while the expanded
    /// strip physically fits next to the left cluster (App Name hidden) and the status cluster. Only
    /// when `n * pitch + chrome + gutter + status + left_min + margins` would literally overflow the
    /// bar (e.g. 35 icons on a 1280 DIP bar) does this bound clamp the rendered set — it is >= 30
    /// icons on any `>= 1280 DIP` bar and >= 17 on any `>= 960 DIP` bar.
    #[inline]
    pub fn physical_tray_capacity_for_width(bar_w: f32, has_battery: bool) -> usize {
        let pitch = MENUBAR_TRAY_ITEM_W_DIP + MENUBAR_TRAY_ITEM_GAP_DIP;
        let chrome = MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP
            + MENUBAR_TRAY_CHEVRON_W_DIP
            + MENUBAR_TRAY_CHEVRON_GAP_DIP;
        let status = if has_battery {
            MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP
        } else {
            MENUBAR_STATUS_CLUSTER_W_DIP
        };
        let reserved = MENUBAR_LEFT_CLUSTER_MIN_W_DIP
            + MENUBAR_SAFE_MARGIN_X_DIP * 2.0
            + MENUBAR_RIGHT_GUTTER_DIP
            + status
            + chrome;
        let avail = (bar_w - reserved).max(0.0);
        ((avail / pitch).floor() as usize).max(MENUBAR_TRAY_COLLAPSED_MAX)
    }

    /// [`Self::physical_tray_capacity_for_width`] for this MenuBar's live width / battery state.
    #[inline]
    pub fn tray_capacity(&self) -> usize {
        Self::physical_tray_capacity_for_width(
            self.window_width_dip,
            self.battery_percent.is_some(),
        )
    }

    /// Partitions `tray_items` into `(collapsible, pinned)` slices in left-to-right display order.
    ///
    /// When `tray_zones_explicit` is set OR at least one item has `is_promoted == true`, items are
    /// partitioned strictly by `is_promoted` (either side may legitimately have `0` items!).
    /// Otherwise (legacy callers/tests with all `is_promoted == false`), the trailing
    /// `MENUBAR_TRAY_COLLAPSED_MAX` items act as pinned and earlier items act as collapsible.
    ///
    /// `max_capacity` is the physical overflow bound from [`Self::tray_capacity`] — never a
    /// hardcoded icon cap — and only clamps when the strip cannot physically fit on screen.
    pub fn partitioned_tray_items(
        &self,
        max_capacity: usize,
    ) -> (Vec<&TrayIconViewItem>, Vec<&TrayIconViewItem>) {
        let has_explicit =
            self.tray_zones_explicit || self.tray_items.iter().any(|item| item.is_promoted);
        if has_explicit {
            let pinned: Vec<&TrayIconViewItem> = self
                .tray_items
                .iter()
                .filter(|item| item.is_promoted)
                .take(max_capacity)
                .collect();
            let coll_cap = max_capacity.saturating_sub(pinned.len());
            let all_coll: Vec<&TrayIconViewItem> = self
                .tray_items
                .iter()
                .filter(|item| !item.is_promoted)
                .collect();
            let skip = all_coll.len().saturating_sub(coll_cap);
            (all_coll[skip..].to_vec(), pinned)
        } else {
            let total = self.tray_items.len();
            let pinned_count = total.min(MENUBAR_TRAY_COLLAPSED_MAX).min(max_capacity);
            let cap = total.min(max_capacity);
            let coll_count = cap.saturating_sub(pinned_count);
            let pinned_start = total.saturating_sub(pinned_count);
            let coll_start = pinned_start.saturating_sub(coll_count);
            (
                self.tray_items[coll_start..pinned_start].iter().collect(),
                self.tray_items[pinned_start..].iter().collect(),
            )
        }
    }

    /// Returns the normalized `[0.0, 1.0]` wallpaper-top polarity blend (`0.0 = dark top -> light ink`,
    /// `1.0 = light top -> dark ink`), returning the exact static endpoint immediately unless a
    /// runtime polarity transition is actively in flight (0 idle wakeups on static snapshots).
    #[inline]
    pub fn effective_light_wallpaper_blend(&self) -> f32 {
        if self.light_wallpaper_blend_armed {
            self.light_wallpaper_blend.pos.clamp(0.0, 1.0)
        } else if self.light_wallpaper_top {
            1.0
        } else {
            0.0
        }
    }

    /// Returns `true` while an adaptive wallpaper polarity transition is actively in flight.
    #[inline]
    pub fn polarity_animating(&self) -> bool {
        self.light_wallpaper_blend_armed && !self.light_wallpaper_blend.settled
    }

    /// Returns the effective foreground opacity (`1.0` active <-> `0.55` inactive secondary display).
    #[inline]
    pub fn effective_foreground_opacity(&self) -> f32 {
        if self.focus_alpha_armed {
            self.focus_alpha_spring
                .pos
                .clamp(MENUBAR_INACTIVE_FOREGROUND_ALPHA, 1.0)
        } else if self.is_active_monitor {
            1.0
        } else {
            MENUBAR_INACTIVE_FOREGROUND_ALPHA
        }
    }

    /// Returns `true` while active/inactive display dimming is transitioning.
    #[inline]
    pub fn focus_alpha_animating(&self) -> bool {
        self.focus_alpha_armed && !self.focus_alpha_spring.settled
    }

    /// Updates `is_active_monitor` with smooth spring dimming (`1.0` <-> `0.55`, instant under `Reduce Motion`).
    pub fn set_active_monitor(&mut self, active: bool) {
        if self.is_active_monitor == active {
            return;
        }
        let prev_alpha = self.effective_foreground_opacity();
        self.is_active_monitor = active;
        let target = if active {
            1.0
        } else {
            MENUBAR_INACTIVE_FOREGROUND_ALPHA
        };
        if self.reduce_motion {
            self.focus_alpha_spring.snap(target);
            self.focus_alpha_armed = false;
        } else {
            if !self.focus_alpha_armed {
                self.focus_alpha_spring.snap(prev_alpha);
            }
            self.focus_alpha_spring.retarget(target);
            self.focus_alpha_armed = !self.focus_alpha_spring.settled;
        }
    }

    /// Sets `tray_expanded` with `SPRING_TRAY_EXPAND` (`0.18s, zeta = 0.94`, or instant snap under
    /// `reduce_motion`), optionally emitting `on_tray_expand_changed`.
    pub fn set_tray_expanded_animated(
        &mut self,
        expanded: bool,
        now: f64,
        notify_callback: bool,
    ) -> Option<TrayTooltipCommand> {
        let cur = self.tray_expand_progress();
        self.tray_expanded = expanded;
        if self.tray_expanded {
            self.tray_peek_anim.snap(0.0);
            self.tray_peek_anim_armed = false;
        } else {
            let cap = self.tray_capacity();
            let (collapsible, pinned) = self.partitioned_tray_items(cap);
            let mut keep_ids: HashSet<String> =
                pinned.into_iter().map(|item| item.id.clone()).collect();
            for item in collapsible {
                if item.is_blinking {
                    keep_ids.insert(item.id.clone());
                }
            }
            let collapsed_ids: Vec<String> = self
                .tray_rects
                .keys()
                .filter(|k| !keep_ids.contains(k.as_str()))
                .cloned()
                .collect();
            for id in collapsed_ids {
                self.tray_rects.remove(&id);
                self.tray_anchors.remove(&id);
                if let Some(ref cb) = self.callbacks.on_tray_rect {
                    cb(Some(id.as_str()), [0.0; 4]);
                }
            }
        }
        let target = if self.tray_expanded { 1.0 } else { 0.0 };
        if self.reduce_motion {
            self.tray_anim.snap(target);
            self.tray_anim_armed = false;
        } else {
            if !self.tray_anim_armed {
                self.tray_anim.snap(cur);
            }
            self.tray_anim_armed = true;
            self.tray_anim.retarget(target);
        }
        if notify_callback && let Some(ref cb) = self.callbacks.on_tray_expand_changed {
            cb(self.tray_expanded);
        }
        self.tray_tooltip.set_suppressed(self.tray_animating(), now)
    }

    /// Toggles `tray_expanded`, arms `SPRING_TRAY_EXPAND` (`0.18s, zeta = 0.94`), notifies
    /// `on_tray_expand_changed`, and suppresses tray tooltips until the animation settles.
    pub fn toggle_tray_expanded(&mut self, now: f64) -> Option<TrayTooltipCommand> {
        let next = !self.tray_expanded;
        self.set_tray_expanded_animated(next, now, true)
    }

    /// Snaps the System Tray expand/collapse animation progress directly to `p` in `[0.0, 1.0]`
    /// (used by headless snapshot tests to inspect intermediate animation frames without poll).
    pub fn set_tray_expand_progress(&mut self, p: f32) {
        self.tray_anim_armed = true;
        self.tray_anim.snap(p.clamp(0.0, 1.0));
    }

    /// Replaces `tray_items` in explicit dual-zone mode (`!is_promoted` = Collapsible,
    /// `is_promoted` = Pinned, supporting 0-item partitions) and prunes stale rects.
    pub fn set_tray_items_explicit(&mut self, items: Vec<TrayIconViewItem>) {
        self.tray_zones_explicit = true;
        self.set_tray_items(items);
    }

    /// Replaces `tray_items` from explicit `(collapsible, pinned)` lists (automatically setting
    /// `is_promoted` flags and `tray_zones_explicit = true`).
    pub fn set_tray_partitioned_items(
        &mut self,
        mut collapsible: Vec<TrayIconViewItem>,
        mut pinned: Vec<TrayIconViewItem>,
    ) {
        for item in &mut collapsible {
            item.is_promoted = false;
        }
        for item in &mut pinned {
            item.is_promoted = true;
        }
        collapsible.extend(pinned);
        self.tray_zones_explicit = true;
        self.set_tray_items(collapsible);
    }

    /// Replaces `tray_items` and prunes stale `tray_anchors`, `tray_rects`, and hovered tooltip
    /// state for any tray icon IDs no longer present in `items` (or hidden collapsed overflow IDs).
    pub fn set_tray_items(&mut self, items: Vec<TrayIconViewItem>) {
        let prev_peek_progress = self.tray_peek_progress();
        let prev_peek_ids = self.active_blinking_collapsible_ids(self.tray_capacity());
        self.tray_items = items;
        if let TrayDragPhase::Active(ref sess) = self.tray_drag
            && !self.tray_items.iter().any(|i| i.id == sess.id)
        {
            let _ = self.cancel_tray_drag(self.last_tray_poll_now.unwrap_or(0.0));
        }
        self.reconcile_tray_auto_peek_from(prev_peek_progress, prev_peek_ids);
        self.prune_stale_tray_geometry();
    }

    /// Records a primary pointer-down on tray icon `id` (`PendingTrayPress`) without firing any
    /// external click callback (`4.0 DIP` click-vs-drag disambiguation), while immediately
    /// hard-hiding any visible built-in tooltip and locking out the current hover cycle.
    pub fn begin_tray_press(
        &mut self,
        id: &str,
        down_x_dip: f32,
        down_y_dip: f32,
        clicks: u32,
    ) -> bool {
        let _ = self.on_tray_mouse_button_down();
        let cap = self.tray_capacity();
        let (collapsible, pinned) = self.partitioned_tray_items(cap);
        let found = pinned
            .iter()
            .position(|it| it.id == id)
            .map(|idx| (TrayZone::Pinned, idx))
            .or_else(|| {
                collapsible
                    .iter()
                    .position(|it| it.id == id)
                    .map(|idx| (TrayZone::Collapsible, idx))
            });
        let Some((origin_zone, origin_index)) = found else {
            return false;
        };

        let expand_progress = self.tray_expand_progress();
        let peek_items = self.tray_auto_peek_items(&collapsible);
        let peek_progress = self.tray_peek_progress();
        let auto_peek_active =
            !self.tray_expanded && expand_progress <= 0.0 && !peek_items.is_empty() && peek_progress > 0.0;

        let has_chevron = !self.tray_items.is_empty()
            && (!collapsible.is_empty()
                || self.tray_expanded
                || expand_progress > 0.0
                || auto_peek_active
                || self.tray_zones_explicit);
        let (base_geom, slot_rel_x) = if auto_peek_active {
            let geom = compute_dual_zone_tray_geometry_ex(
                0.0,
                pinned.len(),
                peek_items.len(),
                has_chevron,
                peek_progress,
                0.0,
                false,
                false,
            );
            let rel_x = match origin_zone {
                TrayZone::Pinned => geom
                    .pinned
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
                TrayZone::Collapsible => peek_items
                    .iter()
                    .position(|it| it.id == id)
                    .and_then(|pi| geom.overflow.get(pi))
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
            };
            (geom, rel_x)
        } else {
            let geom = compute_dual_zone_tray_geometry(
                0.0,
                pinned.len(),
                collapsible.len(),
                has_chevron,
                expand_progress,
                0.0,
                false,
            );
            let rel_x = match origin_zone {
                TrayZone::Pinned => geom
                    .pinned
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
                TrayZone::Collapsible => geom
                    .overflow
                    .get(origin_index)
                    .map_or(-MENUBAR_TRAY_ITEM_W_DIP, |r| r[0]),
            };
            (geom, rel_x)
        };
        let _ = base_geom;

        let icon_rect_dip = self.tray_rects.get(id).copied().unwrap_or([
            down_x_dip - MENUBAR_TRAY_ITEM_W_DIP * 0.5,
            (MENUBAR_HEIGHT_DIP - MENUBAR_TRAY_ITEM_H_DIP) * 0.5,
            MENUBAR_TRAY_ITEM_W_DIP,
            MENUBAR_TRAY_ITEM_H_DIP,
        ]);
        let tray_right_edge_dip = if let Some(strip) = self.tray_strip_rect
            && strip[2] > 0.5
        {
            strip[0] + strip[2]
        } else if icon_rect_dip[2] > 0.5 {
            icon_rect_dip[0] - slot_rel_x
        } else {
            down_x_dip - (slot_rel_x + MENUBAR_TRAY_ITEM_W_DIP * 0.5)
        };

        self.tray_drag = TrayDragPhase::Pending(PendingTrayPress {
            id: id.to_string(),
            origin_zone,
            origin_index,
            down_x_dip,
            down_y_dip,
            tray_right_edge_dip,
            icon_rect_dip,
            clicks,
        });
        true
    }

    /// Updates an active or pending tray press on pointer move.
    ///
    /// - Horizontal travel `< 4.0 DIP`: remains `Pending` (no drag, no displacement).
    /// - Horizontal travel `>= 4.0 DIP`: promotes to [`TrayDragSession`], auto-expands `│` +
    ///   collapsible zone if currently collapsed, hides tooltips/flyouts, engages mouse capture,
    ///   and retargets sibling + divider springs (`SPRING_TRAY_REORDER`).
    pub fn update_tray_drag(&mut self, cursor_x_dip: f32, cursor_y_dip: f32, now: f64) -> bool {
        if !cursor_x_dip.is_finite() || !cursor_y_dip.is_finite() {
            return false;
        }
        match &self.tray_drag {
            TrayDragPhase::Idle => return false,
            TrayDragPhase::Pending(press) => {
                if !should_activate_tray_drag(press.down_x_dip, cursor_x_dip) {
                    return false;
                }
                let press = press.clone();
                let cap = self.tray_capacity();
                let (collapsible_ids, pinned_ids): (Vec<String>, Vec<String>) = {
                    let (collapsible, pinned) = self.partitioned_tray_items(cap);
                    (
                        collapsible.into_iter().map(|it| it.id.clone()).collect(),
                        pinned.into_iter().map(|it| it.id.clone()).collect(),
                    )
                };

                let init_geom = compute_dual_zone_tray_geometry(
                    0.0,
                    pinned_ids.len(),
                    collapsible_ids.len(),
                    true,
                    1.0,
                    0.0,
                    true,
                );
                self.tray_slot_springs.clear();
                for (id, rect) in collapsible_ids.iter().zip(init_geom.overflow.iter()) {
                    if *id != press.id {
                        self.tray_slot_springs
                            .insert(id.clone(), AnalyticSpring1D::new(rect[0]));
                    }
                }
                for (id, rect) in pinned_ids.iter().zip(init_geom.pinned.iter()) {
                    if *id != press.id {
                        self.tray_slot_springs
                            .insert(id.clone(), AnalyticSpring1D::new(rect[0]));
                    }
                }
                self.tray_divider_spring = init_geom.divider.map(|d| AnalyticSpring1D::new(d[0]));

                let rest_collapsible_ids: Vec<String> = collapsible_ids
                    .into_iter()
                    .filter(|id| *id != press.id)
                    .collect();
                let rest_pinned_ids: Vec<String> = pinned_ids
                    .into_iter()
                    .filter(|id| *id != press.id)
                    .collect();

                let auto_expanded_for_drag = !self.tray_expanded;
                if auto_expanded_for_drag {
                    let _ = self.set_tray_expanded_animated(true, now, false);
                }
                if let Some(cmd) = self.tray_tooltip.leave_zone() {
                    self.emit_tray_tooltip_hide_command(cmd);
                }
                let _ = self.tray_tooltip.set_suppressed(true, now);
                if let Some(ref move_cb) = self.callbacks.on_tray_pointer_move {
                    move_cb(None);
                }

                let cursor_rel = cursor_x_dip - press.tray_right_edge_dip;
                let (target_zone, target_index) = compute_tray_drag_target(
                    0.0,
                    rest_collapsible_ids.len(),
                    rest_pinned_ids.len(),
                    press.origin_zone,
                    press.origin_index,
                    cursor_rel,
                );

                let session = TrayDragSession {
                    id: press.id,
                    origin_zone: press.origin_zone,
                    origin_index: press.origin_index,
                    target_zone,
                    target_index,
                    down_x_dip: press.down_x_dip,
                    down_y_dip: press.down_y_dip,
                    tray_right_edge_dip: press.tray_right_edge_dip,
                    cursor_x_dip,
                    cursor_y_dip,
                    auto_expanded_for_drag,
                    rest_collapsible_ids,
                    rest_pinned_ids,
                };
                self.retarget_tray_drag_springs(&session);
                self.tray_drag = TrayDragPhase::Active(session);
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(true);
                }
                return true;
            }
            TrayDragPhase::Active(_) => {}
        }

        let updated_session = if let TrayDragPhase::Active(ref mut sess) = self.tray_drag {
            sess.cursor_x_dip = cursor_x_dip;
            sess.cursor_y_dip = cursor_y_dip;
            let cursor_rel = cursor_x_dip - sess.tray_right_edge_dip;
            let (next_zone, next_index) = compute_tray_drag_target(
                0.0,
                sess.rest_collapsible_ids.len(),
                sess.rest_pinned_ids.len(),
                sess.target_zone,
                sess.target_index,
                cursor_rel,
            );
            sess.target_zone = next_zone;
            sess.target_index = next_index;
            Some(sess.clone())
        } else {
            None
        };
        if let Some(sess) = updated_session {
            self.retarget_tray_drag_springs(&sess);
            true
        } else {
            false
        }
    }

    fn retarget_tray_drag_springs(&mut self, session: &TrayDragSession) {
        let preview = compute_tray_drag_preview_layout(0.0, session, true, 1.0, 0.0);
        let rm = self.reduce_motion;
        for (id, &target_x) in &preview.item_target_x {
            self.tray_slot_springs
                .entry(id.clone())
                .and_modify(|sp| sp.set_target_with_motion(target_x, rm))
                .or_insert_with(|| AnalyticSpring1D::new(target_x));
        }
        if let Some(div_x) = preview.divider_target_x {
            match self.tray_divider_spring.as_mut() {
                Some(sp) => sp.set_target_with_motion(div_x, rm),
                None => self.tray_divider_spring = Some(AnalyticSpring1D::new(div_x)),
            }
        }
    }

    /// Concludes a tray press or drag gesture on primary pointer-up:
    /// - `Pending` (`< 4.0 DIP`): emits [`TrayPointerUpOutcome::Click`] and invokes `on_tray_click`.
    /// - `Active` (`>= 4.0 DIP`): commits new partition & order, releases capture, collapses if
    ///   temporarily auto-expanded, and invokes `on_tray_reorder`.
    pub fn finish_tray_press_or_drag(
        &mut self,
        cursor_x_dip: f32,
        cursor_y_dip: f32,
        now: f64,
    ) -> TrayPointerUpOutcome {
        match std::mem::take(&mut self.tray_drag) {
            TrayDragPhase::Idle => TrayPointerUpOutcome::None,
            TrayDragPhase::Pending(press) => {
                let dx = (cursor_x_dip - press.down_x_dip).abs();
                let dy = (cursor_y_dip - press.down_y_dip).abs();
                let in_vertical_band = dy <= MENUBAR_HEIGHT_DIP + 12.0;
                if dx >= crate::tokens::MENUBAR_TRAY_DRAG_THRESHOLD_DIP || !in_vertical_band {
                    return TrayPointerUpOutcome::None;
                }
                let _ = self.suppress_current_tray_tooltip_hover();
                let event = if press.clicks >= 2 && press.clicks.is_multiple_of(2) {
                    TrayClickEvent::DoubleClick
                } else {
                    TrayClickEvent::LeftClick
                };
                self.tray_rects
                    .insert(press.id.clone(), press.icon_rect_dip);
                self.tray_anchors.insert(
                    press.id.clone(),
                    press.icon_rect_dip[0] + press.icon_rect_dip[2] * 0.5,
                );
                if let Some(ref cb) = self.callbacks.on_tray_click {
                    cb(&press.id, event);
                }
                let _ = self.clear_tray_item_blinking(&press.id);
                TrayPointerUpOutcome::Click {
                    id: press.id,
                    event,
                    icon_rect_dip: press.icon_rect_dip,
                }
            }
            TrayDragPhase::Active(mut session) => {
                if cursor_x_dip.is_finite() && cursor_y_dip.is_finite() {
                    session.cursor_x_dip = cursor_x_dip;
                    session.cursor_y_dip = cursor_y_dip;
                    let cursor_rel = cursor_x_dip - session.tray_right_edge_dip;
                    let (z, idx) = compute_tray_drag_target(
                        0.0,
                        session.rest_collapsible_ids.len(),
                        session.rest_pinned_ids.len(),
                        session.target_zone,
                        session.target_index,
                        cursor_rel,
                    );
                    session.target_zone = z;
                    session.target_index = idx;
                }
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(false);
                }
                self.tray_slot_springs.clear();
                self.tray_divider_spring = None;
                let _ = self.tray_tooltip.set_suppressed(false, now);

                if let Some(commit) = build_tray_reorder_commit(&session) {
                    self.apply_tray_reorder_commit(&commit);
                    if !commit.keep_expanded {
                        let _ = self.set_tray_expanded_animated(false, now, false);
                    }
                    self.prune_stale_tray_geometry();
                    if let Some(ref cb) = self.callbacks.on_tray_reorder {
                        cb(&commit);
                    }
                    TrayPointerUpOutcome::DragCommitted(commit)
                } else {
                    if session.auto_expanded_for_drag {
                        let _ = self.set_tray_expanded_animated(false, now, false);
                    }
                    TrayPointerUpOutcome::DragNoOp {
                        id: session.id,
                        restore_collapsed: session.auto_expanded_for_drag,
                    }
                }
            }
        }
    }

    /// Applies a [`TrayReorderCommit`] immediately to `self.tray_items` in explicit dual-zone mode,
    /// preserving all live `Pixels` textures and tooltips.
    fn apply_tray_reorder_commit(&mut self, commit: &TrayReorderCommit) {
        let mut by_id: HashMap<String, TrayIconViewItem> = self
            .tray_items
            .drain(..)
            .map(|item| (item.id.clone(), item))
            .collect();
        let mut next = Vec::with_capacity(by_id.len());
        for id in &commit.collapsible_ids {
            if let Some(mut item) = by_id.remove(id) {
                item.is_promoted = false;
                next.push(item);
            }
        }
        for id in &commit.pinned_ids {
            if let Some(mut item) = by_id.remove(id) {
                item.is_promoted = true;
                next.push(item);
            }
        }
        for (_, item) in by_id {
            next.push(item);
        }
        self.tray_items = next;
        self.tray_zones_explicit = true;
    }

    /// Cancels any pending press or active drag session (e.g. Escape / `WM_CAPTURECHANGED`).
    pub fn cancel_tray_drag(&mut self, now: f64) -> bool {
        match std::mem::take(&mut self.tray_drag) {
            TrayDragPhase::Idle => false,
            TrayDragPhase::Pending(_) => true,
            TrayDragPhase::Active(session) => {
                if let Some(ref cb) = self.callbacks.on_tray_drag_capture_changed {
                    cb(false);
                }
                self.tray_slot_springs.clear();
                self.tray_divider_spring = None;
                let _ = self.tray_tooltip.set_suppressed(false, now);
                if session.auto_expanded_for_drag {
                    let _ = self.set_tray_expanded_animated(false, now, false);
                }
                true
            }
        }
    }

    /// Prunes `tray_anchors` and `tray_rects` entries that no longer correspond to active
    /// `tray_items` (or hidden non-peeking collapsible items while collapsed).
    pub fn prune_stale_tray_geometry(&mut self) {
        let keep_expanded = self.tray_expanded || self.tray_animating() || self.is_tray_dragging();
        let cap = self.tray_capacity();
        let valid_ids: HashSet<String> = if keep_expanded {
            self.tray_items.iter().map(|item| item.id.clone()).collect()
        } else {
            let (collapsible, pinned) = self.partitioned_tray_items(cap);
            let mut ids: HashSet<String> =
                pinned.into_iter().map(|item| item.id.clone()).collect();
            if self.tray_peek_progress() > 0.0 {
                for item in self.tray_auto_peek_items(&collapsible) {
                    ids.insert(item.id.clone());
                }
            }
            ids
        };
        let all_item_ids: HashSet<&str> =
            self.tray_items.iter().map(|item| item.id.as_str()).collect();

        if let Some(hovered) = self.tray_tooltip.hovered().map(str::to_owned)
            && !all_item_ids.contains(hovered.as_str())
        {
            self.tray_tooltip.leave_icon(&hovered);
        }

        let stale_rect_ids: Vec<String> = self
            .tray_rects
            .keys()
            .filter(|k| !valid_ids.contains(k.as_str()))
            .cloned()
            .collect();
        for id in stale_rect_ids {
            self.tray_rects.remove(&id);
            self.tray_anchors.remove(&id);
            if let Some(ref cb) = self.callbacks.on_tray_rect {
                cb(Some(id.as_str()), [0.0; 4]);
            }
        }
        self.tray_anchors
            .retain(|k, _| valid_ids.contains(k.as_str()));
    }

    /// Drives smooth fullscreen slide-out (`-MENUBAR_HEIGHT_DIP`, alpha `0.0`) or slide-in
    /// (`0.0`, alpha `1.0`) via Rune's `Live` spring animation (or instant snap under Reduce Motion).
    pub fn set_fullscreen_hidden(&mut self, hidden: bool) {
        let target_offset = if hidden {
            [0.0, -crate::menubar::MENUBAR_HEIGHT_DIP]
        } else {
            [0.0, 0.0]
        };
        let target_opacity = if hidden { 0.0 } else { 1.0 };
        set_live2_with_motion(&self.fullscreen_offset, target_offset, self.reduce_motion);
        set_live_with_motion(&self.fullscreen_opacity, target_opacity, self.reduce_motion);
    }

    /// Handles an `Alt + Click` on the MenuBar Clock, toggling Do Not Disturb without opening the
    /// Clock popover and notifying callbacks.
    pub fn handle_clock_alt_click(&mut self) {
        self.do_not_disturb = !self.do_not_disturb;
        if let Some(cb) = &self.callbacks.on_clock_alt_click {
            cb();
        }
        if let Some(cb) = &self.callbacks.on_toggle_dnd {
            cb();
        }
    }

    /// Shows or refreshes the Tahoe top-right mini Volume HUD using `motion_config.tunables.volume_hud_hold_ms`.
    pub fn show_volume_hud(&mut self, level: u8, muted: bool, now_ms: u64) {
        self.volume_hud_visible = true;
        self.volume_hud_level = level.min(100);
        self.volume_hud_muted = muted;
        self.volume_hud_deadline_ms =
            now_ms.saturating_add(u64::from(self.motion_config.tunables.volume_hud_hold_ms));
        self.volume_hud_opacity = 1.0;
    }

    /// Advances the Tahoe mini Volume HUD hold/fade timer to `now_ms`.
    /// Returns `true` while the HUD remains visible or fading.
    pub fn tick_volume_hud(&mut self, now_ms: u64) -> bool {
        if !self.volume_hud_visible {
            self.volume_hud_opacity = 0.0;
            return false;
        }
        if now_ms < self.volume_hud_deadline_ms {
            self.volume_hud_opacity = 1.0;
            return true;
        }
        let fade_ms = if self.reduce_motion {
            self.motion_config.effective_reduce_motion_fade_ms()
        } else {
            self.motion_config.tunables.volume_hud_fade_ms
        };
        if fade_ms == 0 {
            self.volume_hud_visible = false;
            self.volume_hud_opacity = 0.0;
            return false;
        }
        let fade_elapsed = now_ms - self.volume_hud_deadline_ms;
        if fade_elapsed >= u64::from(fade_ms) {
            self.volume_hud_visible = false;
            self.volume_hud_opacity = 0.0;
            false
        } else {
            self.volume_hud_opacity = (1.0 - fade_elapsed as f32 / fade_ms as f32).clamp(0.0, 1.0);
            true
        }
    }

    /// Returns a snapshot [`VolumeHudState`] for rendering the Tahoe mini Volume HUD.
    #[inline]
    pub const fn volume_hud_state(&self) -> VolumeHudState {
        VolumeHudState {
            visible: self.volume_hud_visible,
            level: self.volume_hud_level,
            muted: self.volume_hud_muted,
            deadline_ms: self.volume_hud_deadline_ms,
            opacity: self.volume_hud_opacity,
        }
    }

    /// Returns `true` if `(x_dip, y_dip)` in MenuBar-window DIPs falls inside the Clock button rect.
    #[inline]
    pub fn is_clock_hit_dip(&self, x_dip: f32, y_dip: f32) -> bool {
        let r = self.clock_rect_dip;
        r[2] > 0.5
            && r[3] > 0.5
            && x_dip >= r[0]
            && x_dip <= r[0] + r[2]
            && y_dip >= r[1]
            && y_dip <= r[1] + r[3]
    }
    /// Updates `reduce_transparency` for the MenuBar.
    #[inline]
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Applies top-strip wallpaper luminance with hysteresis (`> 0.56` / `<= 0.48`) to adapt
    /// `TahoeTransparent` MenuBar text & glyph polarity smoothly (`280ms`, instant under Reduce Motion).
    #[inline]
    pub fn update_wallpaper_top_contrast_for_luma(&mut self, mean_luma: f32) -> bool {
        let prev = self.light_wallpaper_top;
        let prev_blend = self.effective_light_wallpaper_blend();
        let next = next_light_wallpaper_top_for_luma(prev, mean_luma);
        self.light_wallpaper_top = next;
        if prev != next {
            let target = if next { 1.0 } else { 0.0 };
            if self.reduce_motion {
                self.light_wallpaper_blend.snap(target);
                self.light_wallpaper_blend_armed = false;
            } else {
                if !self.light_wallpaper_blend_armed {
                    self.light_wallpaper_blend.snap(prev_blend);
                }
                self.light_wallpaper_blend.retarget(target);
                self.light_wallpaper_blend_armed = !self.light_wallpaper_blend.settled;
            }
        }
        next
    }
}

impl Default for MenuBarState {
    fn default() -> Self {
        Self {
            monitor_id: 0,
            is_active_monitor: true,
            active_app_name: String::new(),
            active_window_title: String::new(),
            active_trigger: None,
            tray_items: Vec::new(),
            tray_expanded: false,
            volume_percent: 0,
            is_muted: false,
            battery_percent: None,
            is_charging: false,
            memory_percent: 0,
            network_icon: MenuBarNetworkIconState::Disconnected,
            network_tooltip: String::new(),
            clock_text: String::new(),
            dark: true,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: false,
            locale: UiLocale::default(),
            do_not_disturb: false,
            reduce_motion: false,
            reduce_transparency: false,
            option_alt_held: false,
            motion_config: MotionConfig::default(),
            volume_hud_visible: false,
            volume_hud_level: 0,
            volume_hud_muted: false,
            volume_hud_deadline_ms: 0,
            volume_hud_opacity: 0.0,
            window_width_dip: 1440.0,
            fullscreen_offset: Live::new([0.0, 0.0]),
            fullscreen_opacity: Live::new(1.0),
            tray_anchors: HashMap::new(),
            tray_rects: HashMap::new(),
            tray_chevron_rect: None,
            tray_strip_rect: None,
            tray_zones_explicit: false,
            tray_drag: TrayDragPhase::Idle,
            tray_slot_springs: HashMap::new(),
            tray_divider_spring: None,
            tray_anim: AnalyticSpring1D::normalized(0.0),
            tray_anim_armed: false,
            tray_peek_anim: AnalyticSpring1D::normalized(0.0),
            tray_peek_anim_armed: false,
            tray_peek_last_ids: Vec::new(),
            light_wallpaper_blend: AnalyticSpring1D::normalized(0.0),
            light_wallpaper_blend_armed: false,
            focus_alpha_spring: AnalyticSpring1D::normalized(1.0),
            focus_alpha_armed: false,
            tray_tooltip: TrayTooltipFsm::default(),
            known_custom_flyout_ids: HashSet::new(),
            last_tray_poll_now: None,
            callbacks: MenuBarCallbacks::default(),
            anchors: MenuBarTriggerAnchors::default(),
            clock_rect_dip: [0.0; 4],
        }
    }
}

/// Frame poll hook for `MenuBarState` — steps `SPRING_TRAY_EXPAND` (`T = 0.18s, zeta = 0.94`),
/// `SPRING_TRAY_REORDER` (`T = 0.14s, zeta = 0.95`), polarity/focus springs, and evaluates
/// `TrayTooltipFsm` hover dwell / adjacent-switch debounce timers.
#[allow(clippy::too_many_lines)]
pub fn menubar_poll(s: &mut MenuBarState, now: f64, tx: &mut rune::Tx) -> bool {
    let dt = s
        .last_tray_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    let step_dt = dt;
    s.last_tray_poll_now = Some(now);

    let mut changed = false;
    let desired = if s.tray_expanded { 1.0 } else { 0.0 };
    if !s.tray_anim_armed {
        if s.tray_anim.pos != desired {
            s.tray_anim.snap(desired);
        }
    } else {
        if (s.tray_anim.target - desired).abs() > 1e-4 {
            s.tray_anim.retarget(desired);
        }
        changed |= s
            .tray_anim
            .step_with_motion(SPRING_TRAY_EXPAND, step_dt, s.reduce_motion);
        if s.tray_anim.settled {
            s.tray_anim_armed = false;
            changed = true;
        }
    }

    if !s.tray_slot_springs.is_empty() || s.tray_divider_spring.is_some() {
        for sp in s.tray_slot_springs.values_mut() {
            changed |= sp.step_with_motion(SPRING_TRAY_REORDER, step_dt, s.reduce_motion);
        }
        if let Some(ref mut div_sp) = s.tray_divider_spring {
            changed |= div_sp.step_with_motion(SPRING_TRAY_REORDER, step_dt, s.reduce_motion);
        }
        if !s.is_tray_dragging() && !s.tray_reorder_animating() {
            s.tray_slot_springs.clear();
            s.tray_divider_spring = None;
        }
    }

    let peek_cap = s.tray_capacity();
    let active_peek_ids = s.active_blinking_collapsible_ids(peek_cap);
    let in_full_expand = s.tray_expanded || s.tray_animating() || s.is_tray_dragging();
    let want_peek = !in_full_expand && !active_peek_ids.is_empty();
    if !active_peek_ids.is_empty() {
        s.tray_peek_last_ids = active_peek_ids;
    }
    let desired_peek = if want_peek { 1.0 } else { 0.0 };
    if in_full_expand {
        if s.tray_peek_anim.pos != 0.0 || s.tray_peek_anim_armed {
            s.tray_peek_anim.snap(0.0);
            s.tray_peek_anim_armed = false;
        }
    } else if !s.tray_peek_anim_armed {
        if (s.tray_peek_anim.pos - desired_peek).abs() > 1e-4 {
            s.tray_peek_anim.snap(desired_peek);
            changed = true;
            if desired_peek <= 0.0 {
                s.tray_peek_last_ids.clear();
                s.prune_stale_tray_geometry();
            }
        }
    } else {
        if (s.tray_peek_anim.target - desired_peek).abs() > 1e-4 {
            s.tray_peek_anim.retarget(desired_peek);
        }
        changed |= s
            .tray_peek_anim
            .step_with_motion(SPRING_TRAY_EXPAND, step_dt, s.reduce_motion);
        if s.tray_peek_anim.settled {
            s.tray_peek_anim_armed = false;
            if desired_peek <= 0.0 {
                s.tray_peek_last_ids.clear();
                s.prune_stale_tray_geometry();
            }
            changed = true;
        }
    }

    let desired_polarity = if s.light_wallpaper_top { 1.0 } else { 0.0 };
    if !s.light_wallpaper_blend_armed {
        if s.light_wallpaper_blend.pos != desired_polarity {
            s.light_wallpaper_blend.snap(desired_polarity);
        }
    } else {
        if (s.light_wallpaper_blend.target - desired_polarity).abs() > 1e-4 {
            s.light_wallpaper_blend.retarget(desired_polarity);
        }
        changed |= s.light_wallpaper_blend.step_with_motion(
            SPRING_MENUBAR_POLARITY,
            step_dt,
            s.reduce_motion,
        );
        if s.light_wallpaper_blend.settled {
            s.light_wallpaper_blend_armed = false;
            changed = true;
        }
    }

    let desired_focus_alpha = if s.is_active_monitor {
        1.0
    } else {
        MENUBAR_INACTIVE_FOREGROUND_ALPHA
    };
    if !s.focus_alpha_armed {
        if (s.focus_alpha_spring.pos - desired_focus_alpha).abs() > 1e-4 {
            s.focus_alpha_spring.snap(desired_focus_alpha);
        }
    } else {
        if (s.focus_alpha_spring.target - desired_focus_alpha).abs() > 1e-4 {
            s.focus_alpha_spring.retarget(desired_focus_alpha);
        }
        changed |= s.focus_alpha_spring.step_with_motion(
            SPRING_MENUBAR_FOCUS,
            step_dt,
            s.reduce_motion,
        );
        if s.focus_alpha_spring.settled {
            s.focus_alpha_armed = false;
            changed = true;
        }
    }

    if s.tray_anchors.len() > s.tray_items.len() || s.tray_rects.len() > s.tray_items.len() {
        s.prune_stale_tray_geometry();
    }

    let on_hover = s.callbacks.on_tray_hover.clone();
    let on_hard_hide = s.callbacks.on_tray_tooltip_hard_hide.clone();
    let emit_cmd = |cmd: TrayTooltipCommand| match cmd {
        TrayTooltipCommand::HardHide => {
            if let Some(ref cb) = on_hard_hide {
                cb();
            } else if let Some(ref cb) = on_hover {
                cb(None);
            }
        }
        TrayTooltipCommand::Hide => {
            if let Some(ref cb) = on_hover {
                cb(None);
            }
        }
        TrayTooltipCommand::Show { id } => {
            let Some(ref cb) = on_hover else {
                return;
            };
            let tip = s
                .tray_items
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.tooltip.as_str())
                .unwrap_or("");
            let anchor = s
                .tray_anchors
                .get(&id)
                .copied()
                .unwrap_or_else(|| (s.anchors.control_center_x - 32.0).max(24.0));
            cb(Some((id.as_str(), tip, anchor)));
        }
    };

    if let Some(cmd) = s.tray_tooltip.set_suppressed(
        s.tray_animating() || s.tray_peek_animating() || s.is_tray_dragging(),
        now,
    ) {
        emit_cmd(cmd);
    }
    if let Some(cmd) = s.tray_tooltip.tick(now) {
        emit_cmd(cmd);
    }

    if s.tray_animating()
        || s.tray_peek_animating()
        || s.tray_reorder_animating()
        || s.polarity_animating()
        || s.focus_alpha_animating()
    {
        tx.wake_at(now + 1.0 / 120.0);
    } else {
        s.last_tray_poll_now = None;
        if let Some(deadline) = s.tray_tooltip.next_deadline() {
            tx.wake_after(std::time::Duration::from_secs_f64(
                (deadline - now).max(0.0),
            ));
        }
    }

    changed
}
