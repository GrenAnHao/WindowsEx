//! Dual-plane window-level overlay host (`ContentModalLayer` + `TopmostFloatingLayer`),
//! layout-driven [`AnchorRect`] / [`AnchorRegistry`], global [`FocusManager`], and
//! per-[`WidgetId`] isolated interactive state controllers (`MenuInstanceState`,
//! `SaveDialogInstanceState`).
//!
//! Pure Rune (`#![forbid(unsafe_code)]`, zero Win32 deps, zero hardcoded screen coordinates).

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use rune::{Anim, Curve, Easing, Effect, El, Spring, SpringPair, TextEdit, Transition, Vec2, el};

use crate::controls::CaretBlinkState;
use crate::motion::{
    AnalyticSpring1D, MacMotion, REDUCE_MOTION_DEFAULT_FADE_MS, REDUCE_MOTION_FADE_SPRING,
    SPRING_SHEET,
};
use crate::overlays::menu::{MenuConfirmFlashState, SubmenuSafeTriangle};

/// Hover dwell duration (`140 ms`) before a cascading submenu auto-opens when hovering a parent
/// menu item with a `▸` submenu arrow.
pub const SUBMENU_HOVER_OPEN_DELAY_MS: u64 = 140;

/// Native AppKit menu / pop-up dropdown linear close fade-out duration (`90 ms`).
pub const MENU_CLOSE_FADE_MS: u64 = 90;
/// Native AppKit menu / pop-up dropdown linear close fade-out duration in seconds (`0.090 s`).
pub const MENU_CLOSE_FADE_SECS: f32 = 0.090;

/// Frame-0 locked whole-layer entrance alpha (`1.0`) for floating glass panels (`MacPopover`,
/// `MacAlert`, `MacSaveDialog`, `MacSheet`, `MacNotificationBanner`, `MacMiniHud`).
///
/// Why `1.0` instead of `0.82` on Frame 0: Rune composites `El::liquid_glass` directly onto the
/// linear-light framebuffer (`liquid_glass.wgsl`), so any Frame-0 layer alpha `< 1.0` (e.g. `0.82`)
/// leaves `(1 - 0.82) = 0.18` linear weight of the unblurred white page heading beneath it, which
/// sRGB-encodes to `~121/255` (~48%) readable sharp text bleed-through. Locking Frame-0 opacity at
/// `1.0` while running the `110 ms` anchor micro-scale (`0.96 -> 1.0`) / sheet slide (`-18 -> 0`)
/// guarantees `0.0%` sharp glyph bleed-through from the very first presented frame.
pub const OVERLAY_PANEL_ENTER_ALPHA: f32 = 1.0;
/// Frame-0 anchor micro-scale (`0.96 -> 1.0`) for floating panels (`MacPopover`, `MacAlert`,
/// `MacSaveDialog`).
pub const OVERLAY_PANEL_ENTER_SCALE: f32 = 0.96;
/// Fast snappy entrance duration (`110 ms`) for premultiplied whole-layer overlay reveals.
pub const OVERLAY_PANEL_ENTER_SECS: f32 = 0.110;
/// Crisp linear/ease-in dismissal fade duration (`90 ms`) for floating overlays.
pub const OVERLAY_PANEL_EXIT_SECS: f32 = 0.090;
/// Vertical slide distance (`-18 DIP -> 0`) for `MacSheet` sliding flush out from `titlebar_height`.
pub const SHEET_SLIDE_OFFSET_Y_DIP: f32 = -18.0;

/// Native AppKit Frame-0 menu transition for `MacMenu`, `ContextMenu`, `MacPopUpButton` dropdown,
/// `MacPullDownButton` dropdown, and `MacTooltip`:
/// - Open: instantaneous `100%` material density on Frame 0 (`Effect::IDENTITY` + `Anim::INSTANT`,
///   ZERO slow fade-in).
/// - Close: `90 ms` linear fade-out (`75 ms` linear under `reduce_motion`).
pub fn menu_overlay_transition(reduce_motion: bool) -> (Transition, Anim, Anim) {
    let exit_secs = if reduce_motion {
        REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0
    } else {
        MENU_CLOSE_FADE_SECS
    };
    let tr = Transition {
        insertion: Effect::IDENTITY,
        removal: Effect::opacity(0.0),
        pop_layout: true,
        springs: SpringPair::new(Spring::NONE, Spring::new(exit_secs, 0.0)),
    };
    let enter = Anim::INSTANT;
    let exit: Anim = Curve::tween(exit_secs, Easing::LINEAR).into();
    (tr, enter, exit)
}

/// Pre-composited Frame-0 transition for `MacPopover`, `MacAlert`, `MacSaveDialog`,
/// `MacNotificationBanner`, and `MacMiniHud`:
/// - Open: locked `1.0` whole-layer opacity (`OVERLAY_PANEL_ENTER_ALPHA`, keeping `in_layer = false`
///   so Rune's backdrop blur runs at 100% sigma with 0.0% linear-space bleed on Frame 0) combined
///   with `110 ms` anchor micro-scale (`0.96 -> 1.0`, critically damped snappy spring).
/// - Close: `90 ms` fade-out with anchor micro-scale (`<= 75 ms` pure opacity fade under
///   `reduce_motion`, snapping cleanly on open).
pub fn panel_overlay_transition(anchor: Vec2, reduce_motion: bool) -> (Transition, Anim, Anim) {
    let scale = if reduce_motion {
        1.0
    } else {
        OVERLAY_PANEL_ENTER_SCALE
    };
    let rm_secs = REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0;
    let insertion = Effect {
        opacity: OVERLAY_PANEL_ENTER_ALPHA,
        scale,
        anchor,
        ..Effect::IDENTITY
    };
    let removal = Effect {
        opacity: 0.0,
        scale,
        anchor,
        ..Effect::IDENTITY
    };
    let enter_spring = if reduce_motion {
        Spring::NONE
    } else {
        Spring::new(OVERLAY_PANEL_ENTER_SECS, 0.0)
    };
    let exit_secs = if reduce_motion {
        rm_secs
    } else {
        OVERLAY_PANEL_EXIT_SECS
    };
    let tr = Transition {
        insertion,
        removal,
        pop_layout: true,
        springs: SpringPair::new(enter_spring, Spring::new(exit_secs, 0.0)),
    };
    let enter: Anim = if reduce_motion {
        Anim::INSTANT
    } else {
        enter_spring.into()
    };
    let exit: Anim = Curve::tween(exit_secs, Easing::EASE_IN).into();
    (tr, enter, exit)
}

/// Pre-composited Frame-0 slide-down transition for `MacSheet` emerging flush from `titlebar_height`:
/// - Open: slides smoothly from `-18 DIP -> 0` at locked `1.0` whole-layer opacity
///   (`OVERLAY_PANEL_ENTER_ALPHA`, 100% Tier-3 frosted backdrop density from Frame 0).
/// - Under `reduce_motion`: suppresses spatial slide, snaps on open, and fades cleanly within
///   `<= 75 ms` on close.
pub fn sheet_overlay_transition(reduce_motion: bool) -> (Transition, Anim, Anim) {
    let rm_secs = REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0;
    let offset = if reduce_motion {
        Vec2::ZERO
    } else {
        Vec2::new(0.0, SHEET_SLIDE_OFFSET_Y_DIP)
    };
    let insertion = Effect {
        opacity: OVERLAY_PANEL_ENTER_ALPHA,
        offset,
        ..Effect::IDENTITY
    };
    let removal = Effect {
        opacity: 0.0,
        offset,
        ..Effect::IDENTITY
    };
    let spring = MacMotion::resolve(SPRING_SHEET, reduce_motion);
    let enter_spring = if reduce_motion { Spring::NONE } else { spring };
    let exit_secs = if reduce_motion { rm_secs } else { 0.16 };
    let tr = Transition {
        insertion,
        removal,
        pop_layout: true,
        springs: SpringPair::new(enter_spring, Spring::new(exit_secs, 0.0)),
    };
    let enter: Anim = if reduce_motion {
        Anim::INSTANT
    } else {
        enter_spring.into()
    };
    let exit: Anim = if reduce_motion {
        Curve::tween(rm_secs, Easing::LINEAR).into()
    } else {
        Curve::tween(exit_secs, Easing::EASE_IN).into()
    };
    (tr, enter, exit)
}

/// Signals the optical backdrop pipeline on the exact Frame 0 when an overlay transitions to open
/// so Pass 1A/1B capture & blur execute freshly without stale cached page textures.
#[inline]
pub fn notify_overlay_opened() -> u64 {
    crate::optical::invalidate_backdrop_caches()
}

/// Dismisses all transient in-page overlay controllers (`MenuInstanceState`,
/// `SaveDialogInstanceState`, and optional `FocusManager`) on atomic route switches (Module 4) and
/// invalidates stale backdrop caches.
pub fn dismiss_all_page_overlays(
    menus: &mut [&mut MenuInstanceState],
    save_dialogs: &mut [&mut SaveDialogInstanceState],
    focus: Option<&mut FocusManager>,
) -> u64 {
    for menu in menus {
        menu.reset_transient();
    }
    for dlg in save_dialogs {
        dlg.close_popup();
    }
    if let Some(fm) = focus {
        fm.blur();
    }
    crate::optical::invalidate_backdrop_caches()
}

/// Strongly typed unique widget instance identifier used to isolate focus, popup menus,
/// anchor rectangles, and menu state across multiple live specimens on the same page.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct WidgetId(String);

impl WidgetId {
    #[inline]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Derives a namespaced child identifier (`"{parent}::{suffix}"`).
    #[inline]
    pub fn child(&self, suffix: &str) -> Self {
        Self(format!("{}::{suffix}", self.0))
    }
}

impl fmt::Display for WidgetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for WidgetId {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for WidgetId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

/// Real window-space bounding box recorded from layout (`El::on_layout`), eliminating all
/// hardcoded `(x, y)` popup positioning.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnchorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl AnchorRect {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub const fn from_layout(rect: [f32; 4]) -> Self {
        Self {
            x: rect[0],
            y: rect[1],
            w: rect[2],
            h: rect[3],
        }
    }

    #[inline]
    pub const fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.w, self.h]
    }

    #[inline]
    pub const fn right(self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub const fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub const fn center_x(self) -> f32 {
        self.x + self.w * 0.5
    }

    #[inline]
    pub const fn center_y(self) -> f32 {
        self.y + self.h * 0.5
    }

    #[inline]
    pub fn contains_point(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }

    #[inline]
    pub fn approx_eq(self, other: Self, tol: f32) -> bool {
        (self.x - other.x).abs() <= tol
            && (self.y - other.y).abs() <= tol
            && (self.w - other.w).abs() <= tol
            && (self.h - other.h).abs() <= tol
    }
}

/// Registry mapping trigger [`WidgetId`]s to their live laid-out window-space [`AnchorRect`].
#[derive(Clone, Debug, Default)]
pub struct AnchorRegistry {
    rects: HashMap<WidgetId, AnchorRect>,
}

impl AnchorRegistry {
    #[inline]
    pub fn new() -> Self {
        Self {
            rects: HashMap::new(),
        }
    }

    /// Records a laid-out `[x, y, w, h]` rect for `id`. Returns `true` when changed by `> 0.25pt`.
    pub fn record(&mut self, id: impl Into<WidgetId>, rect: [f32; 4]) -> bool {
        let key = id.into();
        let next = AnchorRect::from_layout(rect);
        if let Some(prev) = self.rects.get(&key)
            && prev.approx_eq(next, 0.25)
        {
            return false;
        }
        self.rects.insert(key, next);
        true
    }

    #[inline]
    pub fn get(&self, id: &str) -> Option<AnchorRect> {
        self.rects.get(&WidgetId::new(id)).copied()
    }

    #[inline]
    pub fn remove(&mut self, id: &str) {
        self.rects.remove(&WidgetId::new(id));
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.rects.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
}

/// Window-wide single-owner keyboard focus manager (`FocusManager { focused_id }`).
///
/// Guarantees that at most ONE text field / focusable control across the entire window holds active
/// focus at any instant, cleanly transferring focus on click, `Tab` / `Shift+Tab`, or blurring on
/// empty canvas click.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusManager {
    pub focused_id: Option<WidgetId>,
}

impl FocusManager {
    #[inline]
    pub const fn new() -> Self {
        Self { focused_id: None }
    }

    /// Moves focus to `id`. Returns `true` if the focused widget changed.
    pub fn focus(&mut self, id: impl Into<WidgetId>) -> bool {
        let next = id.into();
        if self.focused_id.as_ref() == Some(&next) {
            return false;
        }
        self.focused_id = Some(next);
        true
    }

    /// Clears focus (`None`). Returns `true` if a widget was previously focused.
    pub fn blur(&mut self) -> bool {
        self.focused_id.take().is_some()
    }

    /// Clears focus only if `id` is currently focused.
    pub fn blur_if(&mut self, id: &str) -> bool {
        if self.is_focused(id) {
            self.focused_id = None;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn is_focused(&self, id: &str) -> bool {
        self.focused_id
            .as_ref()
            .is_some_and(|w| w.as_str() == id)
    }

    #[inline]
    pub fn focused(&self) -> Option<&WidgetId> {
        self.focused_id.as_ref()
    }

    /// Advances (`backwards == false`) or reverses (`backwards == true`) focus through `order`.
    pub fn focus_cycle(&mut self, order: &[&str], backwards: bool) -> Option<&WidgetId> {
        if order.is_empty() {
            return None;
        }
        let next_idx = match self
            .focused_id
            .as_ref()
            .and_then(|cur| order.iter().position(|&id| id == cur.as_str()))
        {
            Some(i) if backwards => {
                if i == 0 {
                    order.len() - 1
                } else {
                    i - 1
                }
            }
            Some(i) => (i + 1) % order.len(),
            None if backwards => order.len() - 1,
            None => 0,
        };
        self.focused_id = Some(WidgetId::new(order[next_idx]));
        self.focused_id.as_ref()
    }
}

/// Key of the general topmost floating overlay sub-layer (`MacMenu`, `MacPopover`, `MacTooltip`,
/// `PopUpButton` menus) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const TOPMOST_GENERAL_HOST_KEY: &str = "macos-overlay-topmost-general";
/// Key of Channel A (`NotificationLane`) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const NOTIFICATION_LANE_HOST_KEY: &str = "macos-overlay-notification-lane";
/// Key of Channel B (`SystemHudSlot`) inside [`OverlayPlane::TopmostFloatingLayer`].
pub const SYSTEM_HUD_SLOT_HOST_KEY: &str = "macos-overlay-system-hud-slot";

/// Right margin (`16.0 DIP`) locking [`NotificationLane`] banners to the top-right edge.
pub const NOTIFICATION_LANE_MARGIN_RIGHT_DIP: f32 = 16.0;
/// Top gap (`12.0 DIP`) below `titlebar_h` locking [`NotificationLane`] below the titlebar.
pub const NOTIFICATION_LANE_TOP_GAP_DIP: f32 = 12.0;
/// Vertical gap (`10.0 DIP`) separating concurrently stacked banners inside [`NotificationLane`].
pub const NOTIFICATION_LANE_STACK_GAP_DIP: f32 = 10.0;
/// Horizontal slide-in / slide-out travel (`24.0 DIP`) strictly along the top-right X axis.
pub const NOTIFICATION_LANE_SLIDE_X_DIP: f32 = 24.0;
/// Default active lifetime (`5.0 s`) for an auto-dismissing notification banner.
pub const NOTIFICATION_DEFAULT_LIFETIME_SECS: f32 = 5.0;

/// Bottom margin (`56.0 DIP`) locking [`SystemHudSlot`] horizontally centered above the bottom edge.
pub const SYSTEM_HUD_BOTTOM_MARGIN_DIP: f32 = 56.0;
/// Default active lifetime (`2.4 s`) for an auto-dismissing system HUD.
pub const SYSTEM_HUD_DEFAULT_LIFETIME_SECS: f32 = 2.4;

/// Enter spring (`T = 0.22 s`, `zeta = 0.92`) shared by [`NotificationLane`] and [`SystemHudSlot`].
pub const SPRING_OVERLAY_LANE_ENTER: Spring = Spring::new(0.22, 0.08);
/// Critically damped exit spring (`T = 0.14 s`, `zeta = 1.00`) for zero-overshoot fade/slide-out.
pub const SPRING_OVERLAY_LANE_EXIT: Spring = Spring::new(0.14, 0.0);

static NEXT_OVERLAY_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// Monotonically increasing unique identifier assigned to every transient floating overlay
/// instance upon creation, preventing key reuse and cross-instance coordinate aliasing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OverlayInstanceId(pub u64);

impl OverlayInstanceId {
    /// Allocates the next globally unique strictly increasing identifier (`1, 2, 3, ...`).
    #[inline]
    pub fn next() -> Self {
        Self(NEXT_OVERLAY_INSTANCE_ID.fetch_add(1, Ordering::Relaxed))
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Formats a stable Rune element key uniquely scoped to this overlay instance.
    #[inline]
    pub fn scoped_key(self, prefix: &str) -> String {
        format!("{prefix}-{}", self.0)
    }
}

impl fmt::Display for OverlayInstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "overlay#{}", self.0)
    }
}

/// Physical screen-anchor contract encapsulated inside each transient overlay instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayAnchorMode {
    /// Channel A (`NotificationLane`): permanently locked to window top-right
    /// (`x = window_w - banner_w - 16.0`, `y = titlebar_h + 12.0 + stack_offset_y`).
    /// Never reads `window_h` or any bottom / bottom-left coordinate.
    TopRightNotification,
    /// Channel B (`SystemHudSlot`): permanently locked to window bottom-center
    /// (`x = (window_w - hud_w) * 0.5`, `y = window_h - hud_h - 56.0`).
    BottomCenterHud,
}

impl OverlayAnchorMode {
    /// Computes the canonical window-space rect for this anchor mode.
    #[inline]
    pub fn compute_rect(
        self,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        item_w: f32,
        item_h: f32,
        stack_offset_y: f32,
    ) -> AnchorRect {
        let safe_w = if item_w.is_finite() { item_w.max(0.0) } else { 0.0 };
        let safe_h = if item_h.is_finite() { item_h.max(0.0) } else { 0.0 };
        let win_w = if window_w.is_finite() { window_w.max(0.0) } else { 0.0 };
        let win_h = if window_h.is_finite() { window_h.max(0.0) } else { 0.0 };
        let tb_h = if titlebar_h.is_finite() { titlebar_h.max(0.0) } else { 0.0 };
        let stack_y = if stack_offset_y.is_finite() {
            stack_offset_y.max(0.0)
        } else {
            0.0
        };
        match self {
            Self::TopRightNotification => AnchorRect::new(
                (win_w - safe_w - NOTIFICATION_LANE_MARGIN_RIGHT_DIP).max(0.0),
                tb_h + NOTIFICATION_LANE_TOP_GAP_DIP + stack_y,
                safe_w,
                safe_h,
            ),
            Self::BottomCenterHud => AnchorRect::new(
                ((win_w - safe_w) * 0.5).max(0.0),
                (win_h - safe_h - SYSTEM_HUD_BOTTOM_MARGIN_DIP).max(tb_h),
                safe_w,
                safe_h,
            ),
        }
    }
}

/// Lifecycle phase of an individual transient floating overlay instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayLifecyclePhase {
    Entering,
    Active,
    /// Completing exit strictly at its own immutable `frozen_rect` before destruction.
    Dismissing,
}

/// Channel A instance: self-contained top-right notification with its own [`OverlayInstanceId`],
/// immutable-on-dismiss [`AnchorRect`], [`OverlayAnchorMode::TopRightNotification`], and
/// independent enter/exit [`AnalyticSpring1D`].
#[derive(Clone, Debug)]
pub struct NotificationInstance<T> {
    pub id: OverlayInstanceId,
    pub payload: T,
    pub anchor_mode: OverlayAnchorMode,
    pub frozen_rect: AnchorRect,
    pub enter_exit_spring: AnalyticSpring1D,
    pub phase: OverlayLifecyclePhase,
    pub remaining_secs: Option<f32>,
}

impl<T> NotificationInstance<T> {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    /// Transitions this notification into [`OverlayLifecyclePhase::Dismissing`], permanently
    /// freezing `frozen_rect` and retargeting `enter_exit_spring` toward `0.0` while preserving
    /// instantaneous spring velocity (zero snap/reset on mid-flight interruption).
    pub fn begin_dismiss(&mut self, reduce_motion: bool) {
        if self.phase == OverlayLifecyclePhase::Dismissing {
            return;
        }
        self.phase = OverlayLifecyclePhase::Dismissing;
        self.remaining_secs = None;
        if reduce_motion && self.enter_exit_spring.pos <= 0.01 {
            self.enter_exit_spring.snap(0.0);
        } else {
            self.enter_exit_spring.retarget(0.0);
        }
    }

    /// Frame-0 locked `1.0` opacity during entrance/active (zero linear-light glass bleed) and
    /// smooth `1.0 -> 0.0` fade during [`OverlayLifecyclePhase::Dismissing`].
    #[inline]
    pub fn visual_opacity(&self) -> f32 {
        match self.phase {
            OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                OVERLAY_PANEL_ENTER_ALPHA
            }
            OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
        }
    }

    /// Horizontal slide travel along the top-right X axis (`+24 -> 0` on enter, `0 -> +24` on
    /// dismiss; collapsed to `0.0` in-place fade under `reduce_motion`).
    #[inline]
    pub fn visual_slide_offset_x(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 0.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        (1.0 - progress) * NOTIFICATION_LANE_SLIDE_X_DIP
    }

    /// Effective visual window-space rect (`x + slide_x, y, w, h`) strictly locked to top-right.
    #[inline]
    pub fn visual_rect(&self, reduce_motion: bool) -> AnchorRect {
        AnchorRect::new(
            self.frozen_rect.x + self.visual_slide_offset_x(reduce_motion),
            self.frozen_rect.y,
            self.frozen_rect.w,
            self.frozen_rect.h,
        )
    }

    /// Wraps `content` in an explicitly keyed, `frozen_rect`-positioned container for
    /// [`DualPlaneOverlayHost::push_notification`].
    pub fn mount_positioned(&self, content: El, reduce_motion: bool) -> El {
        let slide_x = self.visual_slide_offset_x(reduce_motion);
        let opacity = self.visual_opacity();
        let mut slot = el()
            .key(self.id.scoped_key("macos-notif-inst"))
            .absolute(self.frozen_rect.x, self.frozen_rect.y)
            .transition(Transition::none())
            .motion(Spring::NONE)
            .offset_motion(Anim::INSTANT)
            .instant_changes()
            .child(content);
        if slide_x.abs() > 0.001 {
            slot = slot.offset(slide_x, 0.0);
        }
        if opacity < 0.999 {
            slot = slot.opacity(opacity);
        }
        slot
    }
}

/// **Channel A (`NotificationLane`)**: physically isolated top-right notification stack inside
/// `TopmostFloatingLayer`. Owns per-instance [`OverlayInstanceId`], `frozen_rect`, and
/// `enter_exit_spring`; completely decoupled from [`SystemHudSlot`].
#[derive(Clone, Debug)]
pub struct NotificationLane<T> {
    instances: Vec<NotificationInstance<T>>,
    max_active: usize,
}

impl<T> Default for NotificationLane<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> NotificationLane<T> {
    pub const DEFAULT_MAX_ACTIVE: usize = 3;

    pub fn new() -> Self {
        Self {
            instances: Vec::new(),
            max_active: Self::DEFAULT_MAX_ACTIVE,
        }
    }

    pub fn with_max_active(mut self, max_active: usize) -> Self {
        self.max_active = max_active.max(1);
        self
    }

    /// Spawns a new top-right notification instance with a fresh unique [`OverlayInstanceId`].
    /// If active stack capacity is reached, the oldest active notification transitions to
    /// [`OverlayLifecyclePhase::Dismissing`] strictly at its own `frozen_rect`.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        payload: T,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        banner_w: f32,
        banner_h: f32,
        lifetime_secs: Option<f32>,
        reduce_motion: bool,
    ) -> OverlayInstanceId {
        let active_cnt = self.active_count();
        if active_cnt >= self.max_active
            && let Some(oldest) = self.instances.iter_mut().find(|inst| inst.is_active())
        {
            oldest.begin_dismiss(reduce_motion);
        }
        self.reflow_active_stack(window_w, window_h, titlebar_h);

        let stack_offset_y: f32 = self
            .instances
            .iter()
            .filter(|inst| inst.is_active())
            .map(|inst| inst.frozen_rect.h + NOTIFICATION_LANE_STACK_GAP_DIP)
            .sum();

        let id = OverlayInstanceId::next();
        let frozen_rect = OverlayAnchorMode::TopRightNotification.compute_rect(
            window_w,
            window_h,
            titlebar_h,
            banner_w,
            banner_h,
            stack_offset_y,
        );
        let mut spring = AnalyticSpring1D::normalized(if reduce_motion { 1.0 } else { 0.0 });
        let phase = if reduce_motion {
            OverlayLifecyclePhase::Active
        } else {
            spring.retarget(1.0);
            OverlayLifecyclePhase::Entering
        };
        let sanitized_lifetime = lifetime_secs.filter(|s| s.is_finite() && *s > 0.0);

        self.instances.push(NotificationInstance {
            id,
            payload,
            anchor_mode: OverlayAnchorMode::TopRightNotification,
            frozen_rect,
            enter_exit_spring: spring,
            phase,
            remaining_secs: sanitized_lifetime,
        });
        id
    }

    /// Snaps all currently entering notifications directly to settled [`OverlayLifecyclePhase::Active`]
    /// (for deterministic static CLI `--overlay` snapshot setups).
    pub fn snap_all_active(&mut self) {
        for inst in &mut self.instances {
            if inst.phase == OverlayLifecyclePhase::Entering {
                inst.enter_exit_spring.snap(1.0);
                inst.phase = OverlayLifecyclePhase::Active;
            }
        }
    }

    /// Begins dismissing a specific notification by [`OverlayInstanceId`] strictly at its own
    /// `frozen_rect`.
    pub fn dismiss(&mut self, id: OverlayInstanceId, reduce_motion: bool) -> bool {
        if let Some(inst) = self
            .instances
            .iter_mut()
            .find(|inst| inst.id == id && inst.is_active())
        {
            inst.begin_dismiss(reduce_motion);
            true
        } else {
            false
        }
    }

    /// Begins dismissing the most recently spawned active notification (for layer-by-layer Escape).
    pub fn dismiss_latest(&mut self, reduce_motion: bool) -> bool {
        if let Some(inst) = self
            .instances
            .iter_mut()
            .rev()
            .find(|inst| inst.is_active())
        {
            inst.begin_dismiss(reduce_motion);
            true
        } else {
            false
        }
    }

    /// Begins dismissing all currently active notifications strictly at their respective
    /// `frozen_rect` anchors.
    pub fn dismiss_all_active(&mut self, reduce_motion: bool) -> bool {
        let mut any = false;
        for inst in &mut self.instances {
            if inst.is_active() {
                inst.begin_dismiss(reduce_motion);
                any = true;
            }
        }
        any
    }

    /// Immediately clears all active and dismissing notifications (for atomic `0 ms` route switches).
    pub fn clear_immediate(&mut self) {
        self.instances.clear();
    }

    /// Recomputes top-right coordinates for non-dismissing notifications when the viewport resizes.
    /// Instances already in [`OverlayLifecyclePhase::Dismissing`] keep their `frozen_rect` immutable.
    pub fn sync_viewport(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        self.reflow_active_stack(window_w, window_h, titlebar_h);
    }

    /// Updates a live non-dismissing notification's measured height and reflows active items below
    /// it. Returns `true` if any active rect changed by `> 0.5 pt`.
    pub fn update_measured_height(
        &mut self,
        id: OverlayInstanceId,
        measured_h: f32,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
    ) -> bool {
        if !measured_h.is_finite() || measured_h <= 1.0 {
            return false;
        }
        let mut changed = false;
        if let Some(inst) = self
            .instances
            .iter_mut()
            .find(|inst| inst.id == id && inst.is_active())
            && (inst.frozen_rect.h - measured_h).abs() > 0.5
        {
            inst.frozen_rect.h = measured_h;
            changed = true;
        }
        if changed {
            self.reflow_active_stack(window_w, window_h, titlebar_h);
        }
        changed
    }

    fn reflow_active_stack(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        let mut stack_y = 0.0_f32;
        for inst in &mut self.instances {
            if !inst.is_active() {
                // Dismissing instances NEVER mutate `frozen_rect`.
                continue;
            }
            inst.frozen_rect = inst.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                inst.frozen_rect.w,
                inst.frozen_rect.h,
                stack_y,
            );
            stack_y += inst.frozen_rect.h + NOTIFICATION_LANE_STACK_GAP_DIP;
        }
    }

    /// Advances all enter/exit springs and auto-dismiss lifetimes.
    /// Returns `true` only when visible state (spring value, phase transition, or pruning) changed
    /// so resting active notifications trigger zero redundant view rebuilds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if self.instances.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut visual_changed = false;
        for inst in &mut self.instances {
            match inst.phase {
                OverlayLifecyclePhase::Entering => {
                    if inst.enter_exit_spring.step_with_motion(
                        SPRING_OVERLAY_LANE_ENTER,
                        dt,
                        reduce_motion,
                    ) {
                        visual_changed = true;
                    }
                    if inst.enter_exit_spring.settled {
                        inst.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if let Some(rem) = &mut inst.remaining_secs {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            inst.begin_dismiss(reduce_motion);
                            visual_changed = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    let exit_spring = if reduce_motion {
                        REDUCE_MOTION_FADE_SPRING
                    } else {
                        SPRING_OVERLAY_LANE_EXIT
                    };
                    if inst.enter_exit_spring.step(exit_spring, dt) {
                        visual_changed = true;
                    }
                }
            }
        }
        let prev_len = self.instances.len();
        self.instances.retain(|inst| {
            !(inst.phase == OverlayLifecyclePhase::Dismissing
                && inst.enter_exit_spring.settled
                && inst.enter_exit_spring.pos <= 0.01)
        });
        if self.instances.len() != prev_len {
            visual_changed = true;
        }
        visual_changed
    }

    /// Returns `true` while any instance still needs animation stepping or countdown polling.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        self.instances.iter().any(|inst| {
            inst.phase != OverlayLifecyclePhase::Active || inst.remaining_secs.is_some()
        })
    }

    #[inline]
    pub fn instances(&self) -> &[NotificationInstance<T>] {
        &self.instances
    }

    #[inline]
    pub fn get(&self, id: OverlayInstanceId) -> Option<&NotificationInstance<T>> {
        self.instances.iter().find(|inst| inst.id == id)
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.instances.iter().filter(|inst| inst.is_active()).count()
    }

    #[inline]
    pub fn dismissing_count(&self) -> usize {
        self.instances
            .iter()
            .filter(|inst| inst.is_dismissing())
            .count()
    }

    #[inline]
    pub fn has_active(&self) -> bool {
        self.active_count() > 0
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// Channel B instance: self-contained bottom-center system HUD with its own [`OverlayInstanceId`],
/// immutable-on-dismiss [`AnchorRect`], [`OverlayAnchorMode::BottomCenterHud`], and independent
/// enter/exit [`AnalyticSpring1D`].
#[derive(Clone, Debug)]
pub struct SystemHudInstance<T> {
    pub id: OverlayInstanceId,
    pub payload: T,
    pub anchor_mode: OverlayAnchorMode,
    pub frozen_rect: AnchorRect,
    pub enter_exit_spring: AnalyticSpring1D,
    pub phase: OverlayLifecyclePhase,
    pub remaining_secs: Option<f32>,
}

impl<T> SystemHudInstance<T> {
    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != OverlayLifecyclePhase::Dismissing
    }

    #[inline]
    pub fn is_dismissing(&self) -> bool {
        self.phase == OverlayLifecyclePhase::Dismissing
    }

    /// Transitions this HUD into [`OverlayLifecyclePhase::Dismissing`], permanently freezing
    /// `frozen_rect` and retargeting `enter_exit_spring` toward `0.0` preserving velocity.
    pub fn begin_dismiss(&mut self, reduce_motion: bool) {
        if self.phase == OverlayLifecyclePhase::Dismissing {
            return;
        }
        self.phase = OverlayLifecyclePhase::Dismissing;
        self.remaining_secs = None;
        if reduce_motion && self.enter_exit_spring.pos <= 0.01 {
            self.enter_exit_spring.snap(0.0);
        } else {
            self.enter_exit_spring.retarget(0.0);
        }
    }

    /// Frame-0 locked `1.0` opacity during entrance/active and `1.0 -> 0.0` during dismissal.
    #[inline]
    pub fn visual_opacity(&self) -> f32 {
        match self.phase {
            OverlayLifecyclePhase::Entering | OverlayLifecyclePhase::Active => {
                OVERLAY_PANEL_ENTER_ALPHA
            }
            OverlayLifecyclePhase::Dismissing => self.enter_exit_spring.pos.clamp(0.0, 1.0),
        }
    }

    /// Subtle anchor micro-scale (`0.96 -> 1.0`) centered on the HUD's bottom-center origin
    /// (collapsed to `1.0` under `reduce_motion`).
    #[inline]
    pub fn visual_scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        let progress = self.enter_exit_spring.pos.clamp(0.0, 1.0);
        OVERLAY_PANEL_ENTER_SCALE + (1.0 - OVERLAY_PANEL_ENTER_SCALE) * progress
    }

    /// Wraps `content` in an explicitly keyed, `frozen_rect`-positioned container for
    /// [`DualPlaneOverlayHost::push_system_hud`].
    pub fn mount_positioned(&self, content: El, reduce_motion: bool) -> El {
        let scale = self.visual_scale(reduce_motion);
        let opacity = self.visual_opacity();
        let mut slot = el()
            .key(self.id.scoped_key("macos-hud-inst"))
            .absolute(self.frozen_rect.x, self.frozen_rect.y)
            .origin(0.5, 1.0)
            .transition(Transition::none())
            .motion(Spring::NONE)
            .scale_motion(Anim::INSTANT)
            .instant_changes()
            .child(content);
        if (scale - 1.0).abs() > 0.001 {
            slot = slot.scale(scale);
        }
        if opacity < 0.999 {
            slot = slot.opacity(opacity);
        }
        slot
    }
}

/// **Channel B (`SystemHudSlot`)**: physically isolated bottom-center system HUD slot inside
/// `TopmostFloatingLayer`. Replaces only same-kind HUD instances (letting outgoing HUDs finish
/// fading strictly at their own `frozen_rect`), and NEVER touches or evicts [`NotificationLane`].
#[derive(Clone, Debug)]
pub struct SystemHudSlot<T> {
    active: Option<SystemHudInstance<T>>,
    dismissing: Vec<SystemHudInstance<T>>,
}

impl<T> Default for SystemHudSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SystemHudSlot<T> {
    pub fn new() -> Self {
        Self {
            active: None,
            dismissing: Vec::new(),
        }
    }

    /// Shows a new bottom-center HUD instance with a fresh unique [`OverlayInstanceId`].
    /// Any previously active HUD moves into `dismissing` and finishes fading strictly at its own
    /// `frozen_rect`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        payload: T,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
        hud_w: f32,
        hud_h: f32,
        lifetime_secs: Option<f32>,
        reduce_motion: bool,
    ) -> OverlayInstanceId {
        if let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
        }

        let id = OverlayInstanceId::next();
        let frozen_rect = OverlayAnchorMode::BottomCenterHud.compute_rect(
            window_w,
            window_h,
            titlebar_h,
            hud_w,
            hud_h,
            0.0,
        );
        let mut spring = AnalyticSpring1D::normalized(if reduce_motion { 1.0 } else { 0.0 });
        let phase = if reduce_motion {
            OverlayLifecyclePhase::Active
        } else {
            spring.retarget(1.0);
            OverlayLifecyclePhase::Entering
        };
        let sanitized_lifetime = lifetime_secs.filter(|s| s.is_finite() && *s > 0.0);

        self.active = Some(SystemHudInstance {
            id,
            payload,
            anchor_mode: OverlayAnchorMode::BottomCenterHud,
            frozen_rect,
            enter_exit_spring: spring,
            phase,
            remaining_secs: sanitized_lifetime,
        });
        id
    }

    /// Snaps the active HUD immediately to settled [`OverlayLifecyclePhase::Active`] (for
    /// deterministic static CLI `--overlay` snapshot setups).
    pub fn snap_active(&mut self) {
        if let Some(active) = &mut self.active
            && active.phase == OverlayLifecyclePhase::Entering
        {
            active.enter_exit_spring.snap(1.0);
            active.phase = OverlayLifecyclePhase::Active;
        }
    }

    /// Begins dismissing the active HUD strictly at its own bottom-center `frozen_rect`.
    pub fn dismiss(&mut self, reduce_motion: bool) -> bool {
        if let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
            true
        } else {
            false
        }
    }

    /// Dismisses the active HUD only if its [`OverlayInstanceId`] matches `id`.
    pub fn dismiss_id(&mut self, id: OverlayInstanceId, reduce_motion: bool) -> bool {
        if self.active.as_ref().is_some_and(|inst| inst.id == id) {
            self.dismiss(reduce_motion)
        } else {
            false
        }
    }

    /// Immediately clears active and dismissing HUD instances (for atomic `0 ms` route switches).
    pub fn clear_immediate(&mut self) {
        self.active = None;
        self.dismissing.clear();
    }

    /// Recomputes bottom-center anchor coordinates for the active HUD on viewport resize.
    /// Outgoing `dismissing` HUDs NEVER mutate their `frozen_rect`.
    pub fn sync_viewport(&mut self, window_w: f32, window_h: f32, titlebar_h: f32) {
        if let Some(active) = &mut self.active {
            active.frozen_rect = active.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                active.frozen_rect.w,
                active.frozen_rect.h,
                0.0,
            );
        }
    }

    /// Updates the active HUD's measured dimensions so its `56.0 DIP` bottom margin is exact.
    /// Ignored for dismissing HUDs so their `frozen_rect` stays immutable during fade-out.
    pub fn update_measured_size(
        &mut self,
        id: OverlayInstanceId,
        measured_w: f32,
        measured_h: f32,
        window_w: f32,
        window_h: f32,
        titlebar_h: f32,
    ) -> bool {
        if !measured_w.is_finite()
            || !measured_h.is_finite()
            || measured_w <= 1.0
            || measured_h <= 1.0
        {
            return false;
        }
        if let Some(active) = &mut self.active
            && active.id == id
            && ((active.frozen_rect.w - measured_w).abs() > 0.5
                || (active.frozen_rect.h - measured_h).abs() > 0.5)
        {
            active.frozen_rect = active.anchor_mode.compute_rect(
                window_w,
                window_h,
                titlebar_h,
                measured_w,
                measured_h,
                0.0,
            );
            return true;
        }
        false
    }

    /// Advances active and dismissing HUD springs plus auto-dismiss countdown.
    /// Returns `true` only when visible state changed.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        if self.is_empty() || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut visual_changed = false;

        let mut expired_active = false;
        if let Some(active) = &mut self.active {
            match active.phase {
                OverlayLifecyclePhase::Entering => {
                    if active.enter_exit_spring.step_with_motion(
                        SPRING_OVERLAY_LANE_ENTER,
                        dt,
                        reduce_motion,
                    ) {
                        visual_changed = true;
                    }
                    if active.enter_exit_spring.settled {
                        active.phase = OverlayLifecyclePhase::Active;
                        visual_changed = true;
                    }
                }
                OverlayLifecyclePhase::Active => {
                    if let Some(rem) = &mut active.remaining_secs {
                        *rem -= dt;
                        if *rem <= 0.0 {
                            expired_active = true;
                        }
                    }
                }
                OverlayLifecyclePhase::Dismissing => {
                    expired_active = true;
                }
            }
        }
        if expired_active && let Some(mut prev) = self.active.take() {
            prev.begin_dismiss(reduce_motion);
            self.dismissing.push(prev);
            visual_changed = true;
        }

        let exit_spring = if reduce_motion {
            REDUCE_MOTION_FADE_SPRING
        } else {
            SPRING_OVERLAY_LANE_EXIT
        };
        for inst in &mut self.dismissing {
            if inst.enter_exit_spring.step(exit_spring, dt) {
                visual_changed = true;
            }
        }
        let prev_len = self.dismissing.len();
        self.dismissing.retain(|inst| {
            !(inst.enter_exit_spring.settled && inst.enter_exit_spring.pos <= 0.01)
        });
        if self.dismissing.len() != prev_len {
            visual_changed = true;
        }

        visual_changed
    }

    /// Returns `true` while any HUD spring is in motion or an auto-dismiss countdown is running.
    #[inline]
    pub fn needs_poll(&self) -> bool {
        !self.dismissing.is_empty()
            || self.active.as_ref().is_some_and(|inst| {
                inst.phase != OverlayLifecyclePhase::Active || inst.remaining_secs.is_some()
            })
    }

    #[inline]
    pub fn active(&self) -> Option<&SystemHudInstance<T>> {
        self.active.as_ref()
    }

    #[inline]
    pub fn dismissing(&self) -> &[SystemHudInstance<T>] {
        &self.dismissing
    }

    /// Yields dismissing HUDs first, then the active HUD on top, in deterministic paint order.
    pub fn iter_render_order(&self) -> impl Iterator<Item = &SystemHudInstance<T>> {
        self.dismissing.iter().chain(self.active.iter())
    }

    #[inline]
    pub fn has_active(&self) -> bool {
        self.active.is_some()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.dismissing.is_empty()
    }

    #[inline]
    pub fn total_count(&self) -> usize {
        usize::from(self.active.is_some()) + self.dismissing.len()
    }
}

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

#[cfg(test)]
mod tests;
