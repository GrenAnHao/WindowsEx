use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Live, LiveText, Pixels};

use crate::appearance::GlassEffectStyle;
use crate::dock::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_ICON_BASE_SIZE_DIP, DOCK_MAX_SCALE,
    DOCK_TOOLTIP_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockLayoutConfig,
    compute_dock_pill_bounds_for_layout,
};
use crate::i18n::UiLocale;
use crate::motion::AnalyticSpring1D;
use crate::motion_config::MotionConfig;

use super::super::common::load_straight_rgba_synced;

/// Exact floating Dock squircle geometry in DIPs (logical points) within the Dock window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockBoundsDip {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

impl DockBoundsDip {
    /// Returns true if `(px, py)` in Dock-window DIPs falls inside the pill bounding box.
    #[inline]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && px >= self.x
            && px <= self.x + self.width
            && py >= self.y
            && py <= self.y + self.height
    }

    /// Returns a copy inflated outward by `horizontal` on left/right, `top` upward, and `bottom`
    /// downward (used for expanded Dock edge hysteresis and `WM_NCHITTEST` hit regions).
    #[inline]
    pub fn inflate(self, horizontal: f32, top: f32, bottom: f32) -> Self {
        Self {
            x: self.x - horizontal,
            y: self.y - top,
            width: (self.width + horizontal * 2.0).max(0.0),
            height: (self.height + top + bottom).max(0.0),
            radius: self.radius,
        }
    }
}

/// Result emitted by [`DockState::sample_cursor_for_frame`] on each VSync tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockFrameTickResult {
    pub still_animating: bool,
    pub needs_rebuild: bool,
    pub is_hovering: bool,
    pub pill_bounds: DockBoundsDip,
    pub hit_rect: DockBoundsDip,
}

/// One application item rendered inside the Dock.
#[derive(Clone)]
pub struct DockItemState {
    pub app_id: String,
    pub title: String,
    pub is_pinned: bool,
    pub is_running: bool,
    pub is_background_tray_resident: bool,
    pub is_active: bool,
    pub is_flashing: bool,
    pub unread_count: u32,
    pub icon: Pixels,
    /// Linear-light premultiplied mipmap texture handle for GPU superellipse rendering.
    pub gpu_icon: macos_optical::MipmapIconHandle,
    /// Tracks whether `icon` has been populated with valid RGBA bytes.
    pub has_icon: bool,
    /// Live open window count for this app (`>= 1` shows Window Fan preview instead of hover tooltip).
    pub window_count: usize,
}

impl DockItemState {
    /// Creates a Dock item with no icon loaded yet (renders a stylized macOS fallback tile).
    pub fn new(app_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            app_id: app_id.into(),
            title: title.into(),
            is_pinned: false,
            is_running: false,
            is_background_tray_resident: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            icon: Pixels::new(),
            gpu_icon: macos_optical::MipmapIconHandle::new(),
            has_icon: false,
            window_count: 0,
        }
    }

    /// Creates a Dock item with straight-alpha sRGB RGBA8 icon pixels loaded into [`Pixels`].
    pub fn with_straight_rgba(
        app_id: impl Into<String>,
        title: impl Into<String>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let mut item = Self::new(app_id, title);
        item.set_straight_rgba(width, height, rgba);
        item
    }

    /// Loads straight-alpha sRGB RGBA8 pixels into both [`Pixels`] and [`Self::gpu_icon`].
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba_synced(&self.icon, &self.gpu_icon, width, height, rgba) {
            self.has_icon = true;
        }
    }

    /// Creates a non-running Recent Apps Dock entry (`is_pinned == false, is_running == false`,
    /// renders in Zone 2 without a running indicator dot and promotes in place on launch).
    pub fn new_recent(app_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self::new(app_id, title)
    }

    /// Returns `true` when this entry represents a non-running Recent Apps item (`!is_pinned && !is_running`).
    #[inline]
    pub fn is_recent(&self) -> bool {
        !self.is_pinned && !self.is_running
    }

    /// Creates the virtual pinned Dock Apps Launcher entry (`app_id = "rune:apps"`, never shows a
    /// running dot and never accepts file drops, while participating in pinned reorder & context menu).
    pub fn new_apps_launcher(locale: UiLocale) -> Self {
        let mut item = Self::new(DOCK_APPS_LAUNCHER_APP_ID, locale.strings().dock_apps_label);
        item.is_pinned = true;
        item
    }

    /// Returns `true` when this entry is the virtual `rune:apps` Dock Apps Launcher slot.
    #[inline]
    pub fn is_virtual_apps_launcher(&self) -> bool {
        is_virtual_apps_launcher_id(&self.app_id)
    }
}

/// Returns `true` when `app_id` matches the virtual Dock Apps Launcher identifier (`"rune:apps"`).
#[inline]
pub fn is_virtual_apps_launcher_id(app_id: &str) -> bool {
    app_id.eq_ignore_ascii_case(DOCK_APPS_LAUNCHER_APP_ID)
}

/// Live Downloads Stack folder slot state rendered immediately to the left of the Recycle Bin
/// when `enabled == true`.
#[derive(Clone)]
pub struct DownloadsStackViewState {
    pub enabled: bool,
    pub label: String,
    pub folder_path: String,
    pub icon: Pixels,
    pub gpu_icon: macos_optical::MipmapIconHandle,
    pub has_icon: bool,
    pub locale: UiLocale,
}

impl Default for DownloadsStackViewState {
    fn default() -> Self {
        Self {
            enabled: false,
            label: String::new(),
            folder_path: String::new(),
            icon: Pixels::new(),
            gpu_icon: macos_optical::MipmapIconHandle::new(),
            has_icon: false,
            locale: UiLocale::default(),
        }
    }
}

impl DownloadsStackViewState {
    /// Creates an enabled Downloads Stack slot targeting `folder_path`.
    pub fn enabled(folder_path: impl Into<String>) -> Self {
        Self {
            enabled: true,
            folder_path: folder_path.into(),
            ..Self::default()
        }
    }

    /// Loads straight-alpha sRGB RGBA8 pixels into both [`Pixels`] and [`Self::gpu_icon`].
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba_synced(&self.icon, &self.gpu_icon, width, height, rgba) {
            self.has_icon = true;
        }
    }

    /// Returns the localized hover tooltip text (`下载` / `Downloads` or custom `label` if set).
    pub fn tooltip_text(&self) -> String {
        self.tooltip_text_for(self.locale)
    }

    /// Returns the hover tooltip text formatted for an explicit [`UiLocale`].
    pub fn tooltip_text_for(&self, locale: UiLocale) -> String {
        if !self.label.trim().is_empty() {
            self.label.clone()
        } else {
            locale.strings().dock_downloads_label.to_string()
        }
    }
}

/// Live Recycle Bin state rendered at the right end of the Dock after the vertical divider.
#[derive(Clone)]
pub struct RecycleBinViewState {
    pub is_empty: bool,
    pub item_count: u64,
    pub icon: Pixels,
    pub gpu_icon: macos_optical::MipmapIconHandle,
    pub has_icon: bool,
    pub locale: UiLocale,
}

impl Default for RecycleBinViewState {
    fn default() -> Self {
        Self {
            is_empty: true,
            item_count: 0,
            icon: Pixels::new(),
            gpu_icon: macos_optical::MipmapIconHandle::new(),
            has_icon: false,
            locale: UiLocale::default(),
        }
    }
}

impl RecycleBinViewState {
    /// Loads straight-alpha sRGB RGBA8 pixels into both [`Pixels`] and [`Self::gpu_icon`].
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba_synced(&self.icon, &self.gpu_icon, width, height, rgba) {
            self.has_icon = true;
        }
    }

    /// Returns the localized macOS-style hover tooltip text (`废纸篓（空）` / `Trash (Empty)` or
    /// `废纸篓（N 项）` / `Trash (N items)`).
    pub fn tooltip_text(&self) -> String {
        self.tooltip_text_for(self.locale)
    }

    /// Returns the hover tooltip text formatted for an explicit [`UiLocale`].
    pub fn tooltip_text_for(&self, locale: UiLocale) -> String {
        locale.trash_label(self.is_empty, self.item_count)
    }
}

/// Callback invoked with `app_id` when a Dock icon is primary-clicked.
pub type AppClickCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Callback invoked with `(app_id, anchor_x_dip)` when a Dock icon is right-clicked, where
/// `anchor_x_dip` is the clicked icon's exact horizontal center in Dock-window DIPs.
pub type AppSecondaryClickCallback = Arc<dyn Fn(&str, f32) + Send + Sync>;
/// Callback invoked with `(is_right_click, anchor_x_dip)` when the Dock Recycle Bin is clicked.
pub type RecycleBinClickCallback = Arc<dyn Fn(bool, f32) + Send + Sync>;
/// Callback invoked with `(is_right_click, anchor_x_dip)` when the Dock Downloads Stack slot is clicked.
pub type DownloadsStackClickCallback = Arc<dyn Fn(bool, f32) + Send + Sync>;
/// Callback invoked whenever the floating Dock squircle pill bounds change in DIPs.
pub type DockBoundsCallback = Arc<dyn Fn(DockBoundsDip) + Send + Sync>;
/// Callback invoked whenever Dock springs or launch bounces transition between active and idle.
pub type DockAnimationActiveCallback = Arc<dyn Fn(bool) + Send + Sync>;
/// Callback invoked on pointer-up when a pinned Dock icon is reordered (`from_pin_idx`, `to_pin_idx`, `app_id`).
pub type DockPinReorderCallback = Arc<dyn Fn(usize, usize, &str) + Send + Sync>;
/// Callback invoked on pointer-up when a pinned Dock icon is dragged above the unpin threshold (`app_id`).
pub type DockPinUnpinCallback = Arc<dyn Fn(&str) + Send + Sync>;
/// Callback invoked on pointer-up when a running/recent (unpinned) Dock icon is dropped into the
/// pinned zone (`app_id`, `to_pin_idx` = its live pinned rank at release).
pub type DockPinDragInCallback = Arc<dyn Fn(&str, usize) + Send + Sync>;
/// Callback invoked when Dock pointer drag activates (`true` -> engage `SetCapture` & cancel
/// pending long-press) or ends/cancels (`false` -> release capture).
pub type DockDragCaptureCallback = Arc<dyn Fn(bool) + Send + Sync>;

/// Action callbacks fired by [`dock_view`](crate::dock_view).
#[derive(Clone, Default)]
pub struct DockCallbacks {
    /// Called with `app_id` when the user primary-clicks a Dock icon.
    pub on_click_app: Option<AppClickCallback>,
    /// Called with `app_id` when the user middle-clicks a Dock icon (wheel press -> open new instance).
    pub on_middle_click_app: Option<AppClickCallback>,
    /// Called with `(app_id, anchor_x_dip)` on right-click so `shell-app` opens `PopoverWindow`
    /// centered directly above the clicked icon.
    pub on_secondary_click_app: Option<AppSecondaryClickCallback>,
    /// Called with `(app_id, anchor_x_dip)` after a `450ms` Dock icon long-press.
    pub on_long_press_app: Option<AppSecondaryClickCallback>,
    /// Called with `(is_right_click, anchor_x_dip)` when the user left- or right-clicks the
    /// Recycle Bin at the right end of the Dock.
    pub on_recycle_bin_click: Option<RecycleBinClickCallback>,
    /// Called with `(is_right_click, anchor_x_dip)` when the user left- or right-clicks the
    /// Downloads Stack folder slot immediately left of the Recycle Bin.
    pub on_downloads_stack_click: Option<DownloadsStackClickCallback>,
    /// Called whenever the floating Dock squircle pill bounds change in DIPs so
    /// `shell-compositor` can synchronize its `HostBackdrop` clip and `WM_NCHITTEST` hit regions.
    pub on_bounds_changed: Option<DockBoundsCallback>,
    /// Called when Dock animation activity transitions between `true` (active springs/bounce)
    /// and `false` (settled completely at rest) so `shell-app` can start/stop the frame timer.
    pub on_animation_active: Option<DockAnimationActiveCallback>,
    /// Called on pointer-up when a pinned Dock icon was dragged to a new pinned slot index
    /// `(from_pin_idx, to_pin_idx, app_id)` so `shell-app` can commit `PinStore::move_pin` atomically.
    pub on_reorder_pin: Option<DockPinReorderCallback>,
    /// Called on pointer-up when a pinned Dock icon was released above the `60.0 DIP` upward
    /// drag-out threshold so `shell-app` can commit `PinStore::unpin_app` atomically.
    pub on_unpin_drag_out: Option<DockPinUnpinCallback>,
    /// Called on pointer-up when a running/recent (unpinned) Dock icon was dragged left across the
    /// pinned divider and released inside the pinned zone `(app_id, to_pin_idx)`, so `shell-app`
    /// can persist it via `PinStore` at exactly that pinned slot.
    pub on_pin_drag_in: Option<DockPinDragInCallback>,
    /// Called with `true` when Dock pointer movement crosses the `8.0 DIP` drag threshold (so
    /// `shell-app` engages Win32 `SetCapture` and cancels any pending `450ms` long-press timer)
    /// and `false` when the drag finishes or cancels.
    pub on_drag_capture_changed: Option<DockDragCaptureCallback>,
}

/// Phase of an interactive pinned Dock icon drag gesture.
#[derive(Clone, Debug, PartialEq)]
pub enum DockDragPhase {
    /// No drag gesture in progress.
    Idle,
    /// Primary pointer pressed on an app slot; waiting to exceed `DOCK_DRAG_THRESHOLD_DIP` (`8.0 DIP`).
    /// `origin_index` is the live pinned rank, or the live unpinned rank when `from_unpinned`.
    Pending {
        origin_index: usize,
        app_id: String,
        press_x_dip: f32,
        press_y_dip: f32,
        from_unpinned: bool,
    },
    /// Active drag (`|dx| > 8.0 || |dy| > 8.0`): pointer captured, tooltip suppressed, icon elevated.
    /// For `from_unpinned` drags, `origin_index` is the live unpinned rank to restore on cancel and
    /// `preview_pinned` is `true` while the icon is previewed inside the pinned zone.
    Active {
        origin_index: usize,
        current_index: usize,
        app_id: String,
        press_x_dip: f32,
        press_y_dip: f32,
        pointer_x_dip: f32,
        pointer_y_dip: f32,
        grab_offset_x_dip: f32,
        pending_unpin: bool,
        from_unpinned: bool,
        preview_pinned: bool,
    },
}

/// Complete drag-reorder / drag-out state tracked inside [`DockState`].
#[derive(Clone, Debug, PartialEq)]
pub struct DockDragState {
    pub phase: DockDragPhase,
    /// Suppresses the subsequent click activation right after an active drag finishes.
    pub suppress_next_click: bool,
    pub(crate) suppressed_app_id: Option<String>,
}

impl Default for DockDragState {
    fn default() -> Self {
        Self {
            phase: DockDragPhase::Idle,
            suppress_next_click: false,
            suppressed_app_id: None,
        }
    }
}

/// Outcome returned by [`DockState::on_pointer_up_drag`] so `shell-app` can commit persistent
/// pinned mutations atomically on release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockDragOutcome {
    /// Pointer did not cross the `8.0 DIP` drag threshold; preserve normal click / long-press.
    NotDragged,
    /// Active drag released at its origin slot without crossing the drag-out threshold.
    CancelledOrNoOp,
    /// Active drag moved a pinned icon from `from_index` to `to_index` (indices in live pinned range).
    Reordered {
        app_id: String,
        from_index: usize,
        to_index: usize,
    },
    /// Active drag released above the `60.0 DIP` upward drag-out threshold.
    Unpinned {
        app_id: String,
        origin_index: usize,
    },
    /// Active drag carried a running/recent (unpinned) icon into the pinned zone at `to_index`.
    Pinned {
        app_id: String,
        to_index: usize,
    },
}

/// Computed per-slot resting layout metrics shared by `DockState` math and `dock_view`.
#[derive(Clone, Debug)]
pub(crate) struct DockSlotLayout {
    pub metrics: crate::dock::DockScaleMetrics,
    pub centers: Vec<f32>,
    pub pinned_divider_before_idx: Option<usize>,
    pub pinned_divider_weight: f32,
    pub trailing_divider_weight: f32,
    pub pill_width: f32,
}

/// Per-icon pure-`f32` subpixel live bindings and presence transition state.
///
/// Icons (`icon_pos` + `scale` around `.origin(0.5, 1.0)`) and running indicator dots
/// (`dot_rect` at `(cx - 2.0, dot_y)`) are positioned independently in pure `f32` canvas DIPs
/// without Flex/Taffy layout so vertical lift/bounce never perturbs the flat dot baseline.
#[derive(Clone)]
pub(crate) struct DockMotionSlot {
    pub scale: Live<f32>,
    /// Absolute canvas DIP top-left `[cx - 0.5 * eff + drag_shift_x, icon_bottom_y - eff + bounce_y + hide_y]`
    /// for `.origin(0.5, 1.0)` bottom-centered scaling.
    pub icon_pos: Live<[f32; 2]>,
    /// Absolute canvas DIP rect `[cx - 0.5 * dot_size + drag_shift_x, dot_y + hide_y, dot_size, dot_size]`.
    pub dot_rect: Live<[f32; 4]>,
    pub dot_opacity: Live<f32>,
    /// Legacy mirrors kept in lockstep for existing unit tests (`icon_lift` / `offset_x` / `opacity`).
    pub offset_x: Live<[f32; 2]>,
    pub icon_lift: Live<[f32; 2]>,
    pub opacity: Live<f32>,
    /// Per-icon opacity combining slot presence, Dock hide fadeout, and individual `HSHELL_FLASH`
    /// hidden peek elevation so a flashing icon can jump out while the pill & running dot stay `0.0`.
    pub icon_opacity: Live<f32>,
    /// Scalar mirrors updated in lockstep with Live handles for zero-`.get()` inspection & hit-testing.
    pub last_cx: f32,
    pub last_x0: f32,
    pub last_x1: f32,
    pub last_scale: f32,
    pub last_icon_size: f32,
    pub last_icon_y: f32,
    pub last_offset_x: f32,
    pub last_icon_lift_y: f32,
    pub last_icon_opacity: f32,
    pub last_dot_opacity: f32,
    /// Slot presence (`0.0..=1.0`) scaling horizontal slot width and opacity during entrance/exit.
    pub presence: f32,
    /// `true` while a departing item remains in-place as a collapsing tombstone until `presence < 0.02`.
    pub leaving: bool,
    /// Remembers whether a leaving tombstone originated from Zone 1 (Pinned) so unpinning an item
    /// never spuriously flashes Divider 1 when no Recent/Unpinned apps exist.
    pub was_pinned: bool,
    /// Smooth horizontal sibling offset (DIPs) when a dragged pinned icon crosses into this slot.
    pub drag_shift_x: f32,
    pub bounce_phase: Option<BounceState>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BounceState {
    /// Lazily anchored on the first `step_animations_at` tick so clicking after an idle
    /// 0-FPS pause never expires the bounce immediately against a stale `clock_now`.
    pub started_at: Option<f64>,
    pub total_duration: f64,
    pub hop_period_secs: f64,
    /// Active airborne hop portion of `hop_period_secs` (`0.58 s` gravity-sine hop).
    pub active_hop_secs: f64,
    pub peak_dip: f32,
    pub decay: bool,
    /// `true` uses pure half-sine `sin(PI * u)` (attention bounce); `false` uses parabolic `4u(1-u)`.
    pub sine_wave: bool,
    /// When `true` (`HSHELL_FLASH`), even if the Dock pill is hidden off-screen the single flashing
    /// icon peeks above the bottom screen edge while the pill and `4x4` running dot remain hidden.
    pub peek_above_hidden_dock: bool,
}

impl Default for DockMotionSlot {
    fn default() -> Self {
        Self {
            scale: Live::new(1.0),
            icon_pos: Live::new([0.0, 0.0]),
            dot_rect: Live::new([0.0, 0.0, 4.0, 4.0]),
            dot_opacity: Live::new(1.0),
            offset_x: Live::new([0.0, 0.0]),
            icon_lift: Live::new([0.0, 0.0]),
            opacity: Live::new(1.0),
            icon_opacity: Live::new(1.0),
            last_cx: 0.0,
            last_x0: 0.0,
            last_x1: 0.0,
            last_scale: 1.0,
            last_icon_size: DOCK_ICON_BASE_SIZE_DIP,
            last_icon_y: 0.0,
            last_offset_x: 0.0,
            last_icon_lift_y: 0.0,
            last_icon_opacity: 1.0,
            last_dot_opacity: 1.0,
            presence: 1.0,
            leaving: false,
            was_pinned: false,
            drag_shift_x: 0.0,
            bounce_phase: None,
        }
    }
}

/// Complete state owned by the Dock Rune window.
pub struct DockState {
    pub items: Vec<DockItemState>,
    pub downloads_stack: DownloadsStackViewState,
    pub recycle_bin: RecycleBinViewState,
    pub callbacks: DockCallbacks,
    /// Hovered slot index (`0..items.len()` apps, optional Downloads Stack, trailing Recycle Bin).
    pub hovered_index: Option<usize>,
    /// Active file drag-and-drop highlight target slot (live apps or Recycle Bin; never Downloads Stack).
    pub drag_drop_hover_index: Option<usize>,
    /// Interactive pinned icon drag-reorder / drag-out-to-unpin state machine.
    pub drag: DockDragState,
    pub dark: bool,
    /// Switches `4x4 DIP` running indicator dots to high-contrast dark fill over bright wallpapers.
    pub use_dark_running_dots: bool,
    pub locale: UiLocale,
    /// Disables spatial fisheye magnification, icon lift, and launch/attention bounce when `true`.
    pub reduce_motion: bool,
    /// Replaces translucent Liquid Glass with high-contrast near-opaque matte chrome when `true`.
    pub reduce_transparency: bool,
    /// Selected backdrop frosted glass preset (`LiquidGlass` default).
    pub glass_effect_style: GlassEffectStyle,
    /// Liquid Glass edge refraction intensity percentage (`0..=150`).
    pub glass_refraction_strength: u32,
    /// Mirrors live `VK_MENU` (`Alt`/`Option`) modifier state.
    pub option_alt_held: bool,
    /// 3-tier typed motion configuration.
    pub motion_config: MotionConfig,
    pub(crate) auto_hidden: bool,
    pub window_size: (f32, f32),
    /// Configured resting baseline icon size in DIPs (`32.0..=72.0`, default `44.0`; auto-shrinks down to `24.0`).
    pub(crate) base_icon_dip: f32,
    /// Configured peak fisheye hover magnification factor (`1.0..=2.0`, default `1.48`).
    pub(crate) max_scale: f32,
    /// Optional explicit monitor logical width (DIPs) used alongside `window_size.0` for auto-shrink.
    pub(crate) monitor_width_dip: Option<f32>,
    /// Physical DPI scale factor metadata (never used to `.round()` continuous `f32` coordinates).
    pub(crate) pixel_scale: f32,
    /// Active Edge Hysteresis hover flag (`!is_hovering` enters on `resting_pill_rect`;
    /// `is_hovering` exits only outside `expanded_pill_rect.inflate(16, 28, 12)`).
    pub(crate) is_hovering: bool,
    /// When `true`, live Win32 mode samples the cursor once per VSync in `dock_poll_with_cursor`,
    /// so `dock_view::on_pointer_move_local` skips hover fisheye recomputation (preserving drag).
    pub(crate) external_cursor_sampling: bool,
    /// Enables critically damped horizontal `u_c` interpolation (`SPRING_DOCK_REMOTE_HOVER_X`)
    /// during remote desktop sessions (`SM_REMOTESESSION` / `MOUSE_MOVE_ABSOLUTE`).
    pub(crate) remote_hover_smoothing: bool,
    /// Critically damped horizontal `u_c` spring used only when `effective_hover_x_smoothing()` is true.
    pub(crate) u_c_spring: AnalyticSpring1D,
    /// Last sampled `(cursor_x_dip, now_secs)` used by the coarse-cadence remote input detector.
    pub(crate) last_hover_sample: Option<(f32, f64)>,
    /// Consecutive coarse pointer jumps (`24..=140 ms`, `>= 12 DIP`).
    pub(crate) hover_coarse_streak: u8,
    /// Timestamp (`clock_now`) until which temporary coarse-input horizontal smoothing stays active.
    pub(crate) hover_coarse_until_secs: f64,
    /// Live raw cursor X in Dock canvas DIPs while hovering (for same-frame active-slot targeting).
    pub(crate) active_cursor_x: Option<f32>,
    /// Continuous resting-axis anchor `u_c in [0, L]` while hovering (zero spring lag).
    pub(crate) active_u_c: Option<f32>,
    /// Frozen last valid `u_c` preserved during leave retraction until `E` settles to `0.0`.
    pub(crate) last_u_c: Option<f32>,
    /// Legacy mirrors for `last_pointer_x_in_pill()` compatibility.
    pub(crate) pointer_x_in_pill: Option<f32>,
    pub(crate) last_pointer_x_in_pill: Option<f32>,
    /// Optional set of `app_id`s explicitly tracked as Recent Apps (supplements `!is_pinned && !is_running`).
    pub(crate) recent_app_ids: HashSet<String>,
    /// Motion slots for `0..items.len()` plus `[Downloads Stack?, Recycle Bin]`.
    pub(crate) slots: Vec<DockMotionSlot>,
    pub(crate) divider_pinned_rect: Live<[f32; 4]>,
    pub(crate) divider_trailing_rect: Live<[f32; 4]>,
    pub(crate) divider_pinned_opacity: Live<f32>,
    pub(crate) divider_trailing_opacity: Live<f32>,
    pub(crate) hide_offset_y: Live<[f32; 2]>,
    pub(crate) pill_hide_opacity: Live<f32>,
    pub(crate) current_pill_hide_opacity: f32,
    pub(crate) last_divider_pinned_weight: f32,
    pub(crate) last_divider_trailing_weight: f32,
    pub(crate) pill_rect: Live<[f32; 4]>,
    /// Strictly critically damped (`zeta = 1.00`, enter `0.13s`, exit `0.15s`) fisheye envelope spring.
    pub(crate) envelope_spring: AnalyticSpring1D,
    /// Analytic spring driving vertical hide slide (`SPRING_DOCK_ENTER` vs critically damped `SPRING_DOCK_EXIT`).
    pub(crate) hide_spring_y: AnalyticSpring1D,
    /// Pure opacity fade spring (`<= 80ms`) active when `reduce_motion` is enabled.
    pub(crate) hide_fade_spring: AnalyticSpring1D,
    /// Optional spring override for `hide_spring_y` during single-HWND cross-monitor migration.
    pub(crate) hide_spring_override: Option<rune::Spring>,
    /// Smooth pure-opacity fade handle (`<= 80ms` under Reduce Motion) during cross-monitor present.
    pub(crate) migration_opacity: Live<f32>,
    /// Active fade duration (ms) applied to `migration_opacity` when `reduce_motion` is true.
    pub(crate) migration_fade_ms: u32,
    pub(crate) current_pill_x: f32,
    pub(crate) current_pill_w: f32,
    pub(crate) tooltip_label: String,
    pub(crate) tooltip_live_text: LiveText,
    pub(crate) tooltip_rect: Live<[f32; 4]>,
    pub(crate) tooltip_label_rect: Live<[f32; 4]>,
    pub(crate) tooltip_opacity: Live<f32>,
    pub(crate) tooltip_visible: bool,
    pub(crate) tooltip_suppressed_by_popover: bool,
    pub(crate) tooltip_width_cache: HashMap<String, (f32, f32)>,
    pub(crate) tooltip_measure_count: u64,
    pub(crate) current_tooltip_rect: Option<[f32; 4]>,
    pub(crate) current_tooltip_cx: Option<f32>,
    pub(crate) drag_overlay_offset: Live<[f32; 2]>,
    pub(crate) drag_overlay_opacity: Live<f32>,
    pub(crate) last_reported_bounds: Option<DockBoundsDip>,
    pub(crate) last_animation_active: bool,
    pub(crate) clock_now: f64,
    pub(crate) last_poll_now: Option<f64>,
}

impl Default for DockState {
    fn default() -> Self {
        Self::new(
            Vec::new(),
            DockCallbacks::default(),
            (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        )
    }
}

impl DockState {
    /// Creates a new `DockState` with initial items, callbacks, and logical window size in DIPs.
    pub fn new(
        items: Vec<DockItemState>,
        callbacks: DockCallbacks,
        window_size_dip: (f32, f32),
    ) -> Self {
        let mut slots: Vec<DockMotionSlot> = items
            .iter()
            .map(|item| DockMotionSlot {
                was_pinned: item.is_pinned,
                ..DockMotionSlot::default()
            })
            .collect();
        slots.push(DockMotionSlot::default()); // Recycle Bin (Downloads Stack disabled by default)
        let pinned_count = items.iter().filter(|it| it.is_pinned).count();
        let init_cfg = DockLayoutConfig {
            base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
            max_scale: DOCK_MAX_SCALE,
            pinned_count,
            trailing_utility_count: 1,
        };
        let bounds = compute_dock_pill_bounds_for_layout(
            window_size_dip.0,
            window_size_dip.1,
            items.len(),
            &init_cfg,
        );
        let items_empty = items.is_empty();
        let pill_rect = Live::new([bounds.x, bounds.y, bounds.width, bounds.height]);
        let mut state = Self {
            items,
            downloads_stack: DownloadsStackViewState::default(),
            recycle_bin: RecycleBinViewState::default(),
            callbacks,
            hovered_index: None,
            drag_drop_hover_index: None,
            drag: DockDragState::default(),
            dark: true,
            use_dark_running_dots: false,
            locale: UiLocale::default(),
            reduce_motion: false,
            reduce_transparency: false,
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_refraction_strength: 100,
            option_alt_held: false,
            motion_config: MotionConfig::default(),
            auto_hidden: false,
            window_size: window_size_dip,
            base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
            max_scale: DOCK_MAX_SCALE,
            monitor_width_dip: None,
            pixel_scale: 0.0,
            is_hovering: false,
            external_cursor_sampling: false,
            remote_hover_smoothing: false,
            u_c_spring: AnalyticSpring1D::with_tolerance(0.0, 0.25, 2.0),
            last_hover_sample: None,
            hover_coarse_streak: 0,
            hover_coarse_until_secs: 0.0,
            active_cursor_x: None,
            active_u_c: None,
            last_u_c: None,
            pointer_x_in_pill: None,
            last_pointer_x_in_pill: None,
            recent_app_ids: HashSet::new(),
            slots,
            divider_pinned_rect: Live::new([0.0, 0.0, 1.0, 36.0]),
            divider_trailing_rect: Live::new([0.0, 0.0, 1.0, 36.0]),
            divider_pinned_opacity: Live::new(1.0),
            divider_trailing_opacity: Live::new(1.0),
            hide_offset_y: Live::new([0.0, 0.0]),
            pill_hide_opacity: Live::new(1.0),
            current_pill_hide_opacity: 1.0,
            last_divider_pinned_weight: 0.0,
            last_divider_trailing_weight: if items_empty { 0.0 } else { 1.0 },
            pill_rect,
            envelope_spring: AnalyticSpring1D::with_tolerance(0.0, 0.0005, 0.004),
            hide_spring_y: AnalyticSpring1D::new(0.0),
            hide_fade_spring: AnalyticSpring1D::normalized(1.0),
            hide_spring_override: None,
            migration_opacity: Live::new(1.0),
            migration_fade_ms: 0,
            current_pill_x: bounds.x,
            current_pill_w: bounds.width,
            tooltip_label: String::new(),
            tooltip_live_text: LiveText::new(" "),
            tooltip_rect: Live::new([
                bounds.x + bounds.width * 0.5 - 28.0,
                (bounds.y - 40.0).max(8.0),
                56.0,
                DOCK_TOOLTIP_HEIGHT_DIP,
            ]),
            tooltip_label_rect: Live::new([
                bounds.x + bounds.width * 0.5 - 17.0,
                (bounds.y - 35.0).max(8.0),
                34.0,
                14.0,
            ]),
            tooltip_opacity: Live::new(0.0),
            tooltip_visible: false,
            tooltip_suppressed_by_popover: false,
            tooltip_width_cache: HashMap::new(),
            tooltip_measure_count: 0,
            current_tooltip_rect: None,
            current_tooltip_cx: None,
            drag_overlay_offset: Live::new([0.0, 0.0]),
            drag_overlay_opacity: Live::new(1.0),
            last_reported_bounds: None,
            last_animation_active: false,
            clock_now: 0.0,
            last_poll_now: None,
        };
        state.prewarm_tooltip_widths();
        let _ = state.refresh_live_transforms();
        state.publish_current_pill_rect();
        state
    }
}
