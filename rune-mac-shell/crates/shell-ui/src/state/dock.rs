use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Live, LiveText, Pixels};

use crate::dock::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_CONFIG_MAX_ICON_SIZE_DIP, DOCK_CONFIG_MIN_ICON_SIZE_DIP,
    DOCK_HOVER_HYSTERESIS_BOTTOM_DIP, DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP,
    DOCK_ICON_BASE_SIZE_DIP, DOCK_MAX_MAGNIFY_SCALE, DOCK_MAX_SCALE, DOCK_MIN_MAGNIFY_SCALE,
    DOCK_TOOLTIP_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockLayoutConfig, DockScaleMetrics,
    compute_dock_pill_bounds_for_layout, compute_dock_window_height_dip,
    dock_hide_opacity_for_progress, measure_dock_tooltip_text_dip,
};
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, REDUCE_MOTION_MAX_FADE_MS, SPRING_DOCK_MIGRATE_PRESENT,
    SPRING_DOCK_MIGRATE_RETRACT, SPRING_DOCK_WAKE_FROM_INDICATOR,
};
use crate::motion_config::MotionConfig;
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;

use super::common::{load_straight_rgba_synced, next_dark_running_dots_for_luma};
use super::dock_motion::trim_bounce_to_end_of_current_hop;

/// Hysteresis margin (DIPs) preventing Dock hover slot flicker in the gap between neighbor icons.
pub(super) const DOCK_HOVER_SWITCH_HYSTERESIS_DIP: f32 = 3.0;

/// Soft indicator dot opacity (`0.55`) shown under pinned Dock icons whose process is alive
/// only in the system tray / background with 0 visible or minimized desktop windows.
pub const DOCK_BACKGROUND_RESIDENT_DOT_ALPHA: f32 = 0.55;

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
    pub metrics: DockScaleMetrics,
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
            tooltip_rect: Live::new([bounds.x + bounds.width * 0.5 - 28.0, (bounds.y - 40.0).max(8.0), 56.0, DOCK_TOOLTIP_HEIGHT_DIP]),
            tooltip_label_rect: Live::new([bounds.x + bounds.width * 0.5 - 17.0, (bounds.y - 35.0).max(8.0), 34.0, 14.0]),
            tooltip_opacity: Live::new(0.0),
            tooltip_visible: false,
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

    /// Number of trailing utility slots (`1` for Trash only, `2` when Downloads Stack is enabled).
    #[inline]
    pub fn trailing_utility_count(&self) -> usize {
        1 + usize::from(self.downloads_stack.enabled)
    }

    /// Total number of slots across all three zones (`items.len() + trailing_utility_count()`).
    #[inline]
    pub fn total_slot_count(&self) -> usize {
        self.items.len() + self.trailing_utility_count()
    }

    /// Slot index of the optional Downloads Stack folder immediately left of Recycle Bin, if enabled.
    #[inline]
    pub fn downloads_stack_slot_index(&self) -> Option<usize> {
        self.downloads_stack.enabled.then_some(self.items.len())
    }

    /// Index of the Recycle Bin slot in the Dock's unified slot space.
    #[inline]
    pub fn recycle_bin_slot_index(&self) -> usize {
        self.items.len() + usize::from(self.downloads_stack.enabled)
    }

    /// Returns the active [`DockLayoutConfig`] reflecting resting icon size, hover magnification,
    /// Zone 1 pinned count, and trailing utility count (`1` or `2`).
    pub fn layout_config(&self) -> DockLayoutConfig {
        let zone1_count = self
            .items
            .iter()
            .enumerate()
            .filter(|(i, item)| {
                item.is_pinned
                    || (self.is_slot_leaving(*i)
                        && self.slots.get(*i).is_some_and(|s| s.was_pinned))
            })
            .count();
        DockLayoutConfig {
            base_icon_dip: self.base_icon_dip,
            max_scale: self.max_scale,
            pinned_count: zone1_count,
            trailing_utility_count: self.trailing_utility_count(),
        }
        .normalized()
    }

    /// Updates the Downloads Stack folder slot state (inheriting `self.locale`), adding or removing
    /// its trailing utility motion slot immediately without disturbing pinned apps or Recycle Bin.
    pub fn set_downloads_stack(&mut self, mut stack: DownloadsStackViewState) {
        stack.locale = self.locale;
        let was_enabled = self.downloads_stack.enabled;
        let now_enabled = stack.enabled;
        self.downloads_stack = stack;
        self.prewarm_tooltip_widths();
        self.reconcile_downloads_stack_slot(was_enabled, now_enabled);
    }

    /// Enables or disables the Downloads Stack folder slot immediately left of Recycle Bin.
    pub fn set_downloads_stack_enabled(&mut self, enabled: bool) {
        let was_enabled = self.downloads_stack.enabled;
        if was_enabled == enabled {
            return;
        }
        self.downloads_stack.enabled = enabled;
        self.reconcile_downloads_stack_slot(was_enabled, enabled);
    }

    fn reconcile_downloads_stack_slot(&mut self, was_enabled: bool, now_enabled: bool) {
        let app_count = self.items.len();
        if !was_enabled && now_enabled {
            let insert_at = app_count.min(self.slots.len());
            self.slots.insert(insert_at, DockMotionSlot::default());
        } else if was_enabled && !now_enabled && self.slots.len() > app_count + 1 {
            self.slots.remove(app_count);
        }
        self.sync_slot_count();
        if was_enabled != now_enabled {
            if self.hovered_index.is_some_and(|h| h >= app_count) {
                self.hovered_index = None;
            }
            if self
                .drag_drop_hover_index
                .is_some_and(|d| !self.accepts_file_drop_at_slot(d))
            {
                self.drag_drop_hover_index = None;
            }
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Configures an explicit monitor logical width (DIPs) used for auto-shrink alongside
    /// `window_size.0`, refreshing live geometry immediately.
    pub fn set_monitor_width_dip(&mut self, monitor_width_dip: f32) {
        if !monitor_width_dip.is_finite() || monitor_width_dip <= 0.0 {
            return;
        }
        if self
            .monitor_width_dip
            .is_some_and(|prev| (prev - monitor_width_dip).abs() < 0.01)
        {
            return;
        }
        self.monitor_width_dip = Some(monitor_width_dip);
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Configures the resting baseline icon size in DIPs (`32.0..=72.0 DIP`, default `44.0 DIP`).
    pub fn set_base_icon_size_dip(&mut self, base_icon_dip: f32) {
        if !base_icon_dip.is_finite() {
            return;
        }
        let clamped =
            base_icon_dip.clamp(DOCK_CONFIG_MIN_ICON_SIZE_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP);
        if (self.base_icon_dip - clamped).abs() < 0.01 {
            return;
        }
        self.base_icon_dip = clamped;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the configured resting baseline icon size in DIPs (`32.0..=72.0 DIP`).
    #[inline]
    pub fn base_icon_size_dip(&self) -> f32 {
        self.base_icon_dip
    }

    /// Configures the peak cosine-bell hover magnification factor (`1.0..=2.0`, default `1.48`).
    /// Setting `1.0` cleanly disables magnification and horizontal capsule expansion while keeping
    /// hover tooltips and click interactions intact.
    pub fn set_max_scale(&mut self, max_scale: f32) {
        if !max_scale.is_finite() {
            return;
        }
        let clamped = max_scale.clamp(DOCK_MIN_MAGNIFY_SCALE, DOCK_MAX_MAGNIFY_SCALE);
        if (self.max_scale - clamped).abs() < 1e-4 {
            return;
        }
        self.max_scale = clamped;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the configured peak hover magnification factor (`1.0..=2.0`).
    #[inline]
    pub fn max_scale(&self) -> f32 {
        self.max_scale
    }

    /// Returns the required logical Dock overlay window height in DIPs for the current effective
    /// icon size and magnification factor: `(effective_icon_dip * max_scale + 64.0).max(128.0)`.
    #[inline]
    pub fn recommended_window_height_dip(&self) -> f32 {
        compute_dock_window_height_dip(self.effective_icon_dip(), self.max_scale)
    }

    /// Updates the set of `app_id`s currently displayed in the Recent Apps section.
    pub fn set_recent_app_ids(&mut self, ids: impl IntoIterator<Item = String>) {
        self.recent_app_ids = ids.into_iter().collect();
    }

    /// Returns `true` when slot `index` is a live non-running Recent Apps entry.
    pub fn is_slot_recent(&self, index: usize) -> bool {
        if index >= self.items.len() || self.is_slot_leaving(index) {
            return false;
        }
        let item = &self.items[index];
        !item.is_pinned && (!item.is_running || self.recent_app_ids.contains(&item.app_id))
    }

    /// Promotes a non-running Recent Apps slot matching `app_id` to running in place (`is_running = true`)
    /// without shifting its slot index or triggering an entrance fade-in pop.
    pub fn promote_recent_to_running(&mut self, app_id: &str) -> Option<usize> {
        let idx = self.find_live_app_index(app_id)?;
        if let Some(item) = self.items.get_mut(idx) {
            item.is_running = true;
        }
        self.recent_app_ids.remove(app_id);
        if let Some(slot) = self.slots.get_mut(idx) {
            slot.leaving = false;
            slot.presence = 1.0;
            slot.opacity.snap(1.0);
        }
        let _ = self.refresh_live_transforms();
        Some(idx)
    }

    /// Explicitly sets whether running indicator dots use high-contrast dark fill (`true` on bright
    /// wallpapers, `false` for `#D8FFFFFF` light dots on dark wallpapers).
    pub fn set_use_dark_running_dots(&mut self, use_dark: bool) {
        self.use_dark_running_dots = use_dark;
    }

    /// Updates `use_dark_running_dots` from a sampled desktop wallpaper strip mean luminance (`0..=1`)
    /// with hysteresis (`> 0.53 -> true`, `<= 0.45 -> false`) and returns the new flag.
    pub fn update_running_dot_contrast_for_luma(&mut self, mean_luma: f32) -> bool {
        let next = next_dark_running_dots_for_luma(self.use_dark_running_dots, mean_luma);
        self.use_dark_running_dots = next;
        next
    }

    /// Returns whether slot `slot_index` accepts external OLE file drops (`true` for live regular
    /// apps and Recycle Bin; `false` for leaving tombstones, virtual `rune:apps` launcher,
    /// Downloads Stack, and out-of-range indices).
    #[inline]
    pub fn accepts_file_drop_at_slot(&self, slot_index: usize) -> bool {
        if slot_index < self.items.len() {
            !self.is_slot_leaving(slot_index) && !self.items[slot_index].is_virtual_apps_launcher()
        } else {
            slot_index == self.recycle_bin_slot_index()
        }
    }

    /// Returns the active [`DockScaleMetrics`] computed for the current three-zone layout and
    /// monitor width budget. When `monitor_width_dip` has been set explicitly by `shell-app`, it is
    /// used directly so bucketed SwapChain window widths (`window_size.0 < monitor_width_dip`) never
    /// trigger premature auto-shrink before window resize completes; otherwise falls back to
    /// `window_size.0`.
    pub fn scale_metrics(&self) -> DockScaleMetrics {
        let budget_w = match self.monitor_width_dip {
            Some(mw) if mw.is_finite() && mw > 0.0 => mw,
            _ => self.window_size.0,
        };
        let cfg = self.layout_config();
        DockScaleMetrics::for_layout(self.items.len(), &cfg, budget_w)
    }

    /// Returns the active effective resting icon size in DIPs (`24.0..=base_icon_dip`).
    #[inline]
    pub fn effective_icon_dip(&self) -> f32 {
        self.scale_metrics().effective_icon_dip
    }

    /// Returns the active resting Dock pill height in DIPs (`64.0` when unshrunk at `44.0 DIP`).
    #[inline]
    pub fn current_pill_height_dip(&self) -> f32 {
        self.scale_metrics().pill_height_dip
    }

    /// Returns slot `index`'s current presence (`0.0..=1.0`; `1.0` for the trailing Recycle Bin).
    #[inline]
    pub fn slot_presence(&self, index: usize) -> f32 {
        if index < self.items.len() {
            self.slots
                .get(index)
                .map_or(1.0, |slot| slot.presence.clamp(0.0, 1.0))
        } else {
            1.0
        }
    }

    /// Returns `true` if slot `index` is currently a departing tombstone animating out to `0.0`.
    #[inline]
    pub fn is_slot_leaving(&self, index: usize) -> bool {
        index < self.items.len() && self.slots.get(index).is_some_and(|slot| slot.leaving)
    }

    /// Returns the number of live (non-leaving) application items currently on the Dock.
    pub fn live_item_count(&self) -> usize {
        (0..self.items.len())
            .filter(|&i| !self.is_slot_leaving(i))
            .count()
    }

    /// Returns references to all live (non-leaving) application items in slot order.
    pub fn live_items(&self) -> Vec<&DockItemState> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (!self.is_slot_leaving(i)).then_some(item))
            .collect()
    }

    /// Returns the number of live (non-leaving) pinned application items.
    pub fn pinned_count(&self) -> usize {
        self.items
            .iter()
            .enumerate()
            .filter(|(i, item)| item.is_pinned && !self.is_slot_leaving(*i))
            .count()
    }

    /// Finds the visual slot index of a live (non-leaving) app matching `app_id`.
    pub fn find_live_app_index(&self, app_id: &str) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .find_map(|(i, item)| (item.app_id == app_id && !self.is_slot_leaving(i)).then_some(i))
    }

    /// Returns whether any app slot has an active `presence` entrance or exit transition.
    pub fn has_active_presence_transitions(&self) -> bool {
        let app_count = self.items.len();
        self.slots.iter().take(app_count).any(|slot| {
            let target = if slot.leaving { 0.0 } else { 1.0 };
            slot.leaving || (slot.presence - target).abs() > 1e-4
        })
    }

    /// Returns whether any sibling slot still has a non-zero horizontal drag-reorder slide offset.
    pub fn has_active_drag_slide(&self) -> bool {
        self.slots.iter().any(|slot| slot.drag_shift_x.abs() > 1e-3)
    }

    /// Computes exact per-slot resting centers, presence-weighted gaps, dual divider weights, and
    /// resting pill width in one shared pure pass used by layout, hit-testing, fisheye, and view.
    pub(crate) fn compute_slot_layout(&self) -> DockSlotLayout {
        let metrics = self.scale_metrics();
        let app_count = self.items.len();
        let trailing_count = self.trailing_utility_count();

        let mut zone1_max_p = 0.0_f32;
        let mut zone2_max_p = 0.0_f32;
        let mut has_zone1 = false;
        let mut first_zone2: Option<usize> = None;
        for i in 0..app_count {
            let p = self.slot_presence(i);
            let in_zone1 = self.items[i].is_pinned
                || (self.is_slot_leaving(i) && self.slots.get(i).is_some_and(|s| s.was_pinned));
            if in_zone1 {
                has_zone1 = true;
                zone1_max_p = zone1_max_p.max(p);
            } else {
                if first_zone2.is_none() {
                    first_zone2 = Some(i);
                }
                zone2_max_p = zone2_max_p.max(p);
            }
        }
        let (pinned_divider_before_idx, pinned_divider_weight) = match (has_zone1, first_zone2) {
            (true, Some(split_idx)) => (Some(split_idx), zone1_max_p * zone2_max_p),
            _ => (None, 0.0),
        };

        let mut cursor_x = metrics.pad_x_dip;
        let mut centers = Vec::with_capacity(app_count + trailing_count);
        let mut zone_prev_max_p = 0.0_f32;
        let mut all_prev_max_p = 0.0_f32;

        for i in 0..app_count {
            let p = self.slot_presence(i);
            if pinned_divider_before_idx == Some(i) {
                if pinned_divider_weight > 0.0 {
                    cursor_x += (metrics.divider_side_margin_dip * 2.0 + metrics.divider_width_dip)
                        * pinned_divider_weight;
                }
                zone_prev_max_p = 0.0;
            }
            let gap_before = if i == 0 || pinned_divider_before_idx == Some(i) {
                0.0
            } else {
                metrics.icon_gap_dip * p * zone_prev_max_p
            };
            cursor_x += gap_before;
            let slot_w = metrics.effective_icon_dip * p;
            centers.push(cursor_x + slot_w * 0.5);
            cursor_x += slot_w;
            zone_prev_max_p = zone_prev_max_p.max(p);
            all_prev_max_p = all_prev_max_p.max(p);
        }

        let trailing_divider_weight = if app_count == 0 { 0.0 } else { all_prev_max_p };
        if trailing_divider_weight > 0.0 {
            cursor_x += (metrics.divider_side_margin_dip * 2.0 + metrics.divider_width_dip)
                * trailing_divider_weight;
        }
        if self.downloads_stack.enabled {
            centers.push(cursor_x + metrics.effective_icon_dip * 0.5);
            cursor_x += metrics.effective_icon_dip + metrics.icon_gap_dip;
        }
        centers.push(cursor_x + metrics.effective_icon_dip * 0.5);
        cursor_x += metrics.effective_icon_dip;
        let pill_width = (cursor_x + metrics.pad_x_dip).min(self.window_size.0.max(0.0));

        DockSlotLayout {
            metrics,
            centers,
            pinned_divider_before_idx,
            pinned_divider_weight,
            trailing_divider_weight,
            pill_width,
        }
    }

    /// Replaces the Dock items list by diffing previous vs incoming `app_id` sequences:
    /// - Preserves live spring handles & bounces for continuing apps (including in-place Recent ->
    ///   Running promotion with the same `app_id` so the slot never jumps or pops).
    /// - Initializes newly added unpinned apps at `presence = 0.0` (or `1.0` under `Reduce Motion`).
    /// - Retains removed items in-place as `leaving = true` tombstones until `presence < 0.02`
    ///   (or prunes immediately under `Reduce Motion`).
    /// - Preserves in-flight pinned drag preview ordering if an active drag is currently underway.
    #[allow(clippy::too_many_lines)]
    pub fn set_items(&mut self, mut incoming: Vec<DockItemState>) {
        // A running/recent icon previewed inside the pinned zone mid-drag stays pinned in the
        // preview until release, even though the tracker still reports it as unpinned.
        if let DockDragPhase::Active {
            ref app_id,
            from_unpinned: true,
            preview_pinned: true,
            ..
        } = self.drag.phase
        {
            for item in incoming.iter_mut().filter(|item| item.app_id == *app_id) {
                item.is_pinned = true;
            }
        }
        self.sync_slot_count();
        let prev_app_count = self.items.len();
        let trailing_slots = self.slots.split_off(prev_app_count.min(self.slots.len()));
        let prev_items = std::mem::take(&mut self.items);
        let prev_slots = std::mem::take(&mut self.slots);

        let mut prev_entries: Vec<(usize, Option<(DockItemState, DockMotionSlot)>)> = prev_items
            .into_iter()
            .zip(prev_slots)
            .enumerate()
            .map(|(i, pair)| (i, Some(pair)))
            .collect();

        let mut prev_index_by_id: HashMap<String, usize> =
            HashMap::with_capacity(prev_entries.len());
        for (idx, (_, entry)) in prev_entries.iter().enumerate() {
            if let Some((item, _)) = entry {
                prev_index_by_id.insert(item.app_id.clone(), idx);
            }
        }

        // If a pinned drag is currently active, preserve the live in-flight pinned preview order
        // while keeping the exact `incoming` relative order (`first_seen_seq`) for all unpinned
        // and newly added items.
        let ordered_incoming: Vec<DockItemState> = if self.is_dragging() {
            let mut incoming_by_id: HashMap<String, DockItemState> =
                HashMap::with_capacity(incoming.len());
            let mut incoming_order: Vec<String> = Vec::with_capacity(incoming.len());
            for item in incoming {
                incoming_order.push(item.app_id.clone());
                incoming_by_id.insert(item.app_id.clone(), item);
            }
            let mut pinned_out = Vec::with_capacity(incoming_order.len());
            for (_, entry) in &prev_entries {
                if let Some((old_item, old_slot)) = entry
                    && old_item.is_pinned
                    && !old_slot.leaving
                    && let Some(updated) = incoming_by_id.remove(&old_item.app_id)
                {
                    if updated.is_pinned {
                        pinned_out.push(updated);
                    } else {
                        // Became unpinned externally while dragging: return to map so it keeps its
                        // exact `incoming` unpinned order.
                        incoming_by_id.insert(updated.app_id.clone(), updated);
                    }
                }
            }
            let mut unpinned_out = Vec::new();
            for id in incoming_order {
                if let Some(item) = incoming_by_id.remove(&id) {
                    if item.is_pinned {
                        pinned_out.push(item);
                    } else {
                        unpinned_out.push(item);
                    }
                }
            }
            pinned_out.extend(unpinned_out);
            pinned_out
        } else {
            incoming
        };

        let mut next_items = Vec::with_capacity(ordered_incoming.len());
        let mut next_slots =
            Vec::with_capacity(ordered_incoming.len() + self.trailing_utility_count());

        for item in ordered_incoming {
            if let Some(&old_pos) = prev_index_by_id.get(&item.app_id)
                && let Some((_, mut old_slot)) = prev_entries[old_pos].1.take()
            {
                old_slot.leaving = false;
                old_slot.was_pinned = item.is_pinned;
                if item.is_active
                    && let Some(b) = old_slot.bounce_phase
                    && b.sine_wave
                {
                    old_slot.bounce_phase =
                        trim_bounce_to_end_of_current_hop(b, self.clock_now);
                }
                if self.reduce_motion {
                    old_slot.presence = 1.0;
                    old_slot.opacity.snap(1.0);
                    old_slot.drag_shift_x = 0.0;
                }
                next_items.push(item);
                next_slots.push(old_slot);
            } else {
                let mut slot = DockMotionSlot {
                    was_pinned: item.is_pinned,
                    ..DockMotionSlot::default()
                };
                if !item.is_pinned && !self.reduce_motion {
                    slot.presence = 0.0;
                    slot.opacity.snap(0.0);
                } else {
                    slot.presence = 1.0;
                    slot.opacity.snap(1.0);
                }
                next_items.push(item);
                next_slots.push(slot);
            }
        }

        // Retain removed items in-place as `leaving = true` tombstones unless Reduce Motion is on.
        if !self.reduce_motion {
            for (old_idx, maybe_pair) in prev_entries {
                if let Some((mut old_item, mut old_slot)) = maybe_pair
                    && old_slot.presence >= 0.02
                {
                    old_slot.was_pinned = old_item.is_pinned || old_slot.was_pinned;
                    old_item.is_pinned = false;
                    old_item.is_running = false;
                    old_item.is_active = false;
                    old_item.is_flashing = false;
                    old_slot.leaving = true;
                    old_slot.bounce_phase = None;
                    old_slot.drag_shift_x = 0.0;
                    let insert_at = old_idx.min(next_items.len());
                    next_items.insert(insert_at, old_item);
                    next_slots.insert(insert_at, old_slot);
                }
            }
        }

        next_slots.extend(trailing_slots);
        self.items = next_items;
        self.slots = next_slots;
        self.sync_slot_count();

        // Re-sync pending/active drag indices after tombstone insertion or external refreshes.
        // `origin_index` stores the tombstone-immune live pinned rank (`0..pinned_count`), while
        // `current_index` tracks the live visual index in `self.items`.
        let pending_target = match &self.drag.phase {
            DockDragPhase::Pending {
                app_id,
                from_unpinned,
                ..
            } => Some((app_id.clone(), *from_unpinned)),
            _ => None,
        };
        if let Some((target_id, from_unpinned)) = pending_target {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned != from_unpinned && !self.slots[i].leaving)
                    .then_some(i)
            });
            if let Some(found_idx) = found {
                let rank = if from_unpinned {
                    self.live_unpinned_rank(found_idx)
                } else {
                    self.live_pinned_rank(found_idx)
                };
                if let DockDragPhase::Pending {
                    ref mut origin_index,
                    ..
                } = self.drag.phase
                {
                    *origin_index = rank;
                }
            } else {
                self.drag.phase = DockDragPhase::Idle;
            }
        }

        let active_target = match &self.drag.phase {
            DockDragPhase::Active {
                app_id,
                from_unpinned,
                preview_pinned,
                ..
            } => Some((app_id.clone(), !*from_unpinned || *preview_pinned, *from_unpinned)),
            _ => None,
        };
        if let Some((target_id, expect_pinned, from_unpinned)) = active_target {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned == expect_pinned && !self.slots[i].leaving)
                    .then_some(i)
            });
            if let Some(found_idx) = found {
                let live_pinned = self.pinned_count();
                if let DockDragPhase::Active {
                    ref mut origin_index,
                    ref mut current_index,
                    ..
                } = self.drag.phase
                {
                    *current_index = found_idx;
                    if !from_unpinned {
                        *origin_index = (*origin_index).min(live_pinned.saturating_sub(1));
                    }
                }
            } else {
                self.drag.phase = DockDragPhase::Idle;
                if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                    cb(false);
                }
            }
        }

        let max_valid_slot = self.total_slot_count().saturating_sub(1);
        if let Some(hover_idx) = self.hovered_index
            && (hover_idx > max_valid_slot || self.is_slot_leaving(hover_idx))
        {
            self.hovered_index = None;
        }
        if let Some(drop_idx) = self.drag_drop_hover_index
            && !self.accepts_file_drop_at_slot(drop_idx)
        {
            self.drag_drop_hover_index = None;
        }

        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
        if !self.is_hovering && self.envelope_spring.pos <= 1e-4 {
            let bounds = self.current_resting_bounds();
            self.current_pill_x = bounds.x;
            self.current_pill_w = bounds.width;
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// Pre-measures and caches single-line tooltip `(width_dip, height_dip)` for every current
    /// slot label so hovering/sweeping across icons never invokes font shaping per frame.
    pub(crate) fn prewarm_tooltip_widths(&mut self) {
        if self.tooltip_width_cache.len() > 128 {
            self.tooltip_width_cache.clear();
        }
        let mut labels: Vec<String> = self.items.iter().map(|it| it.title.clone()).collect();
        if self.downloads_stack.enabled {
            labels.push(self.downloads_stack.tooltip_text_for(self.locale));
        }
        labels.push(self.recycle_bin.tooltip_text_for(self.locale));
        for label in labels {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.tooltip_width_cache.entry(label)
            {
                let dims = measure_dock_tooltip_text_dip(entry.key());
                entry.insert(dims);
                self.tooltip_measure_count = self.tooltip_measure_count.saturating_add(1);
            }
        }
    }

    #[inline]
    pub(super) fn cached_tooltip_text_size(&mut self, label: &str) -> (f32, f32) {
        if let Some(&dims) = self.tooltip_width_cache.get(label) {
            return dims;
        }
        let dims = measure_dock_tooltip_text_dip(label);
        self.tooltip_width_cache.insert(label.to_owned(), dims);
        self.tooltip_measure_count = self.tooltip_measure_count.saturating_add(1);
        dims
    }

    /// Returns total number of times font shaping measured a Dock tooltip string (remains constant
    /// during mouse sweeps across cached slot titles).
    #[inline]
    pub fn tooltip_measure_count(&self) -> u64 {
        self.tooltip_measure_count
    }

    /// Returns the active same-canvas hover tooltip text (empty when hidden).
    #[inline]
    pub fn tooltip_label(&self) -> &str {
        if self.tooltip_visible {
            self.tooltip_label.as_str()
        } else {
            ""
        }
    }

    /// Returns the active same-canvas hover tooltip horizontal center X in canvas DIPs, if visible.
    #[inline]
    pub fn tooltip_center_x_dip(&self) -> Option<f32> {
        self.tooltip_visible.then_some(self.current_tooltip_cx).flatten()
    }

    /// Returns the active same-canvas hover tooltip `[x, y, width, height]` in canvas DIPs, if visible.
    #[inline]
    pub fn tooltip_rect_dip(&self) -> Option<[f32; 4]> {
        self.tooltip_visible
            .then_some(self.current_tooltip_rect)
            .flatten()
    }

    /// Returns whether the Dock is currently inside its active Edge Hysteresis hover state.
    #[inline]
    pub fn is_hovering(&self) -> bool {
        self.is_hovering
    }

    /// Enables or disables external VSync single-sample cursor feeding (`dock_poll_with_cursor`).
    #[inline]
    pub fn set_external_cursor_sampling(&mut self, enabled: bool) {
        self.external_cursor_sampling = enabled;
    }

    /// Returns whether external VSync single-sample cursor feeding is active.
    #[inline]
    pub fn uses_external_cursor_sampling(&self) -> bool {
        self.external_cursor_sampling
    }

    /// Immediately snaps the fisheye `envelope_alpha` (`0.0..=1.0`) for deterministic headless
    /// snapshots and benchmarks, recomputing all live transforms and capsule bounds in lockstep.
    pub fn snap_fisheye_envelope(&mut self, alpha: f32) {
        self.envelope_spring.snap(alpha.clamp(0.0, 1.0));
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the current fisheye hover envelope multiplier (`0.0..=1.0`).
    #[inline]
    pub fn fisheye_envelope_alpha(&self) -> f32 {
        self.envelope_spring.pos.clamp(0.0, 1.0)
    }

    /// Returns the preserved horizontal pointer coordinate inside the resting Dock pill (if any).
    #[inline]
    pub fn last_pointer_x_in_pill(&self) -> Option<f32> {
        self.last_pointer_x_in_pill
    }

    /// Returns whether the hover tooltip pill is currently visible.
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.tooltip_visible
    }

    /// Updates the Recycle Bin visual state (inheriting `self.locale`) and refreshes the tooltip
    /// if currently hovered.
    pub fn set_recycle_bin(&mut self, mut recycle_bin: RecycleBinViewState) {
        recycle_bin.locale = self.locale;
        self.recycle_bin = recycle_bin;
        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
    }

    /// Updates the active [`UiLocale`] for the Dock, Downloads Stack, and Recycle Bin tooltips.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
        self.downloads_stack.locale = locale;
        self.recycle_bin.locale = locale;
        self.prewarm_tooltip_widths();
        let _ = self.refresh_live_transforms();
    }

    /// Full vertical hide travel distance (DIPs), clearing pill height + bottom margin + full
    /// `POPOVER_SHADOW_MARGIN_DIP` (`36.0 DIP`) so zero soft-shadow bleed remains at bottom edge.
    #[inline]
    pub fn auto_hide_hidden_offset_y(&self) -> f32 {
        (self.scale_metrics().pill_height_dip
            + DOCK_BOTTOM_MARGIN_DIP
            + POPOVER_SHADOW_MARGIN_DIP)
            .max(DOCK_AUTO_HIDE_OFFSET_Y_DIP)
    }

    #[inline]
    pub(super) fn auto_hide_target_y(&self) -> f32 {
        if self.auto_hidden {
            self.auto_hide_hidden_offset_y()
        } else {
            0.0
        }
    }

    #[inline]
    pub(super) fn effective_hide_opacity(&self) -> f32 {
        if self.reduce_motion {
            self.hide_fade_spring.pos.clamp(0.0, 1.0)
        } else {
            let hidden_off = self.auto_hide_hidden_offset_y().max(1.0);
            dock_hide_opacity_for_progress(self.hide_spring_y.pos / hidden_off)
        }
    }

    pub(super) fn sync_pill_hide_opacity_handles(&mut self) -> f32 {
        let eff = self.effective_hide_opacity();
        self.current_pill_hide_opacity = eff;
        self.pill_hide_opacity.set(eff);
        self.divider_pinned_opacity
            .set(self.last_divider_pinned_weight * eff);
        self.divider_trailing_opacity
            .set(self.last_divider_trailing_weight * eff);
        eff
    }

    /// Returns the current pill & baseline running-dot opacity multiplier (`0.0..=1.0`).
    #[inline]
    pub fn pill_hide_opacity_value(&self) -> f32 {
        self.current_pill_hide_opacity
    }

    /// Returns slot `index`'s latest vertical icon lift/bounce offset in DIPs (negative = upward).
    #[inline]
    pub fn slot_icon_lift_y(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_icon_lift_y)
    }

    /// Returns slot `index`'s latest icon opacity (`0.0..=1.0`).
    #[inline]
    pub fn slot_icon_opacity(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_icon_opacity)
    }

    /// Returns slot `index`'s latest running-indicator dot opacity (`0.0..=1.0`).
    #[inline]
    pub fn slot_dot_opacity(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_dot_opacity)
    }

    /// Returns slot `index`'s latest horizontal fisheye offset in DIPs.
    #[inline]
    pub fn slot_offset_x(&self, index: usize) -> f32 {
        self.slots.get(index).map_or(0.0, |s| s.last_offset_x)
    }

    /// Returns `true` when Dock is hidden off-screen and at least one app icon is actively jumping
    /// above the screen bottom edge for `HSHELL_FLASH`.
    pub fn has_active_hidden_attention_peek(&self) -> bool {
        self.auto_hidden
            && !self.reduce_motion
            && self
                .slots
                .iter()
                .any(|s| s.bounce_phase.is_some_and(|b| b.peek_above_hidden_dock))
    }

    /// Updates `reduce_motion` and immediately settles/suppresses spatial animations and presence
    /// transitions if enabled.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.envelope_spring.snap(0.0);
            self.prune_leaving_slots_immediately();
            for slot in &mut self.slots {
                slot.bounce_phase = None;
                slot.presence = 1.0;
                slot.leaving = false;
                slot.drag_shift_x = 0.0;
                slot.opacity.snap(1.0);
            }
            let target_y = self.auto_hide_target_y();
            self.hide_spring_y.snap(target_y);
            self.hide_fade_spring
                .snap(if self.auto_hidden { 0.0 } else { 1.0 });
        } else {
            self.hide_fade_spring.snap(1.0);
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates the 3-tier [`MotionConfig`] for the Dock.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Highlights a live Dock slot (app or Recycle Bin) as a file drag-and-drop target without
    /// shifting the bottom running-dot baseline. Leaving tombstones and the Downloads Stack slot
    /// are strictly excluded (`DROPEFFECT_NONE`).
    pub fn set_drag_drop_hover_index(&mut self, index: Option<usize>) {
        self.drag_drop_hover_index = index.filter(|&i| self.accepts_file_drop_at_slot(i));
    }

    /// Updates `unread_count` badges across existing Dock items in place without rebuilding icons,
    /// returning `true` if any badge value changed.
    pub fn sync_unread_counts(&mut self, counts: &[u32]) -> bool {
        let mut changed = false;
        for (item, &next_count) in self.items.iter_mut().zip(counts.iter()) {
            if item.unread_count != next_count {
                item.unread_count = next_count;
                changed = true;
            }
        }
        changed
    }

    /// Enables or disables Smart Auto-Hide slide (`0.0 <-> auto_hide_hidden_offset_y()`)
    /// using asymmetric springs (`SPRING_DOCK_ENTER` on reveal, critically damped `SPRING_DOCK_EXIT`
    /// `ζ = 1.00` on hide, or `<= 80 ms` pure in-place opacity fade under `reduce_motion`).
    /// Preserves instantaneous velocity on mid-flight reversals and cancels active pointer drag on hide.
    pub fn set_auto_hidden(&mut self, hidden: bool) {
        let prev_hidden = self.auto_hidden;
        self.auto_hidden = hidden;
        self.hide_spring_override = None;
        if self.reduce_motion {
            if !hidden {
                self.hide_spring_y.snap(0.0);
                if prev_hidden && self.hide_fade_spring.pos < 0.99 {
                    self.hide_fade_spring.snap(0.0);
                    self.hide_fade_spring.retarget(1.0);
                } else {
                    self.hide_fade_spring.snap(1.0);
                }
            } else if !prev_hidden && self.hide_fade_spring.pos > 0.01 {
                self.hide_spring_y.snap(0.0);
                self.hide_fade_spring.retarget(0.0);
            } else {
                self.hide_spring_y.snap(self.auto_hide_hidden_offset_y());
                self.hide_fade_spring.snap(0.0);
            }
        } else {
            self.hide_fade_spring.snap(1.0);
            let target_y = self.auto_hide_target_y();
            self.hide_spring_y.retarget(target_y);
        }
        if hidden {
            self.cancel_drag();
            self.clear_hover_state_immediately();
        }
        let _ = self.refresh_live_transforms();
        if self.reduce_motion {
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// Immediately snaps Smart Auto-Hide to its settled pose (`0.0` visible or
    /// `auto_hide_hidden_offset_y()` hidden) and publishes the updated pill rect to
    /// `on_bounds_changed` without waiting for poll ticks.
    pub fn snap_auto_hidden(&mut self, hidden: bool) {
        self.auto_hidden = hidden;
        self.hide_spring_override = None;
        self.migration_fade_ms = 0;
        self.migration_opacity.snap(1.0);
        let target_y = self.auto_hide_target_y();
        self.hide_spring_y.snap(target_y);
        self.hide_fade_spring.snap(if hidden { 0.0 } else { 1.0 });
        if hidden {
            self.cancel_drag();
            self.clear_hover_state_immediately();
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Starts the `RetractOld` slide-down phase off the previous monitor (`duration_ms = 95ms`
    /// critically damped `ζ = 1.00`, or instant `0ms` when `reduce_motion` / already hidden).
    pub fn start_migration_retract(&mut self, duration_ms: u32) {
        self.auto_hidden = true;
        self.cancel_drag();
        self.clear_hover_state_immediately();
        let target_y = self.auto_hide_target_y();
        if duration_ms == 0 || self.reduce_motion {
            self.hide_spring_override = None;
            self.hide_spring_y.snap(target_y);
            self.hide_fade_spring.snap(0.0);
            let _ = self.refresh_live_transforms();
            self.publish_current_pill_rect();
        } else {
            self.hide_fade_spring.snap(1.0);
            let spring = if duration_ms == 95 {
                SPRING_DOCK_MIGRATE_RETRACT
            } else {
                rune::Spring::new((duration_ms as f32 / 1000.0).max(0.05), 0.0)
            };
            self.hide_spring_override = Some(spring);
            self.hide_spring_y.retarget(target_y);
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Starts the `PresentNew` reveal phase after single-HWND relocation onto a new monitor:
    /// - Under normal motion: begins tucked below the screen and springs up via `SPRING_DOCK_MIGRATE_PRESENT` (`0.21s, ζ = 0.86`).
    /// - Under `Reduce Motion`: places immediately at resting position and runs a `<= 80ms` opacity fade.
    pub fn start_migration_present(&mut self, duration_ms: u32, reduce_motion_fade_ms: u32) {
        self.cancel_drag();
        self.clear_hover_state_immediately();
        if self.reduce_motion {
            self.snap_auto_hidden(false);
            let fade_ms = reduce_motion_fade_ms.min(REDUCE_MOTION_MAX_FADE_MS);
            self.migration_fade_ms = fade_ms;
            if fade_ms > 0 {
                self.migration_opacity.snap(0.0);
                self.migration_opacity.set(1.0);
            } else {
                self.migration_opacity.snap(1.0);
            }
        } else {
            self.migration_fade_ms = 0;
            self.migration_opacity.snap(1.0);
            self.snap_auto_hidden(true);
            self.auto_hidden = false;
            self.hide_fade_spring.snap(1.0);
            let spring = if duration_ms == 210 {
                SPRING_DOCK_MIGRATE_PRESENT
            } else {
                rune::Spring::new((duration_ms as f32 / 1000.0).max(0.08), 0.14)
            };
            self.hide_spring_override = Some(spring);
            self.hide_spring_y.retarget(0.0);
        }
        let _ = self.refresh_live_transforms();
        self.sync_animation_active();
    }

    /// Returns the live animated Dock pill rectangle handle (`[x, y, width, height]` in DIPs)
    /// stepped frame-by-frame by [`dock_poll`].
    pub fn pill_rect_live(&self) -> &Live<[f32; 4]> {
        &self.pill_rect
    }

    /// Returns whether Smart Auto-Hide is currently hiding the Dock.
    pub fn is_auto_hidden(&self) -> bool {
        self.auto_hidden
    }

    /// Returns normalized Dock retraction progress in `[0.0, 1.0]` (`0.0` expanded, `1.0` hidden).
    #[inline]
    pub fn hide_progress(&self) -> f32 {
        if self.reduce_motion {
            (1.0 - self.hide_fade_spring.pos).clamp(0.0, 1.0)
        } else {
            let max_off = self.auto_hide_hidden_offset_y().max(1.0);
            (self.hide_spring_y.pos / max_off).clamp(0.0, 1.0)
        }
    }

    /// Reveals the Dock smoothly from the bottom Home Indicator center using
    /// [`SPRING_DOCK_WAKE_FROM_INDICATOR`] (`response = 0.22s, ζ = 0.94`), or a `<= 80 ms` pure
    /// opacity fade when `reduce_motion` is active.
    pub fn wake_from_home_indicator(&mut self) {
        let prev_hidden = self.auto_hidden;
        self.auto_hidden = false;
        self.cancel_drag();
        self.clear_hover_state_immediately();
        self.migration_fade_ms = 0;
        self.migration_opacity.snap(1.0);
        if self.reduce_motion {
            self.hide_spring_override = None;
            self.hide_spring_y.snap(0.0);
            if prev_hidden && self.hide_fade_spring.pos < 0.99 {
                self.hide_fade_spring.snap(0.0);
                self.hide_fade_spring.retarget(1.0);
            } else {
                self.hide_fade_spring.snap(1.0);
            }
        } else {
            self.hide_fade_spring.snap(1.0);
            self.hide_spring_override = Some(SPRING_DOCK_WAKE_FROM_INDICATOR);
            self.hide_spring_y.retarget(0.0);
        }
        let _ = self.refresh_live_transforms();
        if self.reduce_motion {
            self.publish_current_pill_rect();
        }
        self.sync_animation_active();
    }

    /// Returns the current animated vertical slide offset in DIPs (`0.0` visible ..
    /// `DOCK_AUTO_HIDE_OFFSET_Y_DIP` hidden).
    pub fn auto_hide_offset_y(&self) -> f32 {
        self.hide_spring_y.pos
    }

    /// Stores the active physical DPI scale factor metadata (`> 0.0`). Dock geometry remains
    /// pure unrounded `f32` subpixel coordinates across all DPI scales.
    pub fn set_pixel_scale(&mut self, scale: f32) {
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        if (self.pixel_scale - scale).abs() <= 1e-4 {
            return;
        }
        self.pixel_scale = scale;
    }

    #[inline]
    pub(super) fn clear_hover_state_immediately(&mut self) {
        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.last_u_c = None;
        self.pointer_x_in_pill = None;
        self.last_pointer_x_in_pill = None;
        self.envelope_spring.snap(0.0);
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
    }

    /// Updates the cached logical window size (DIPs) and refreshes pure `f32` pill bounds immediately.
    pub fn set_window_size(&mut self, width_dip: f32, height_dip: f32) {
        if (self.window_size.0 - width_dip).abs() < 0.01
            && (self.window_size.1 - height_dip).abs() < 0.01
        {
            return;
        }
        self.window_size = (width_dip, height_dip);
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Returns the pure `f32` resting (unmagnified, visible) Dock pill bounds in canvas DIPs
    /// (zero `.round()` / `.floor()` quantization).
    pub fn current_resting_bounds(&self) -> DockBoundsDip {
        let layout = self.compute_slot_layout();
        let width = layout.pill_width;
        let height = layout.metrics.pill_height_dip;
        let x = ((self.window_size.0 - width) * 0.5).max(0.0);
        let y = (self.window_size.1 - DOCK_BOTTOM_MARGIN_DIP - height).max(0.0);
        DockBoundsDip {
            x,
            y,
            width,
            height,
            radius: layout.metrics.pill_radius_dip,
        }
    }

    /// Returns the current live-animated pure `f32` Dock pill bounds in canvas DIPs (matching both
    /// Rune's drawn `dock-pill-bg` and DirectComposition's `HostBackdrop` clip, including Smart
    /// Auto-Hide vertical slide offset, with zero `.round()` quantization).
    pub fn current_animated_bounds(&self) -> DockBoundsDip {
        let rest = self.current_resting_bounds();
        DockBoundsDip {
            x: self.current_pill_x,
            y: rest.y + self.hide_spring_y.pos,
            width: self.current_pill_w,
            height: rest.height,
            radius: rest.radius,
        }
    }

    /// Returns the live interactive client hit rectangle in canvas DIPs for `WM_NCHITTEST` and
    /// `Edge Hysteresis` lock:
    /// - Hidden (`auto_hidden && hide_y > 12`): empty `0x0` rect (100% `HTTRANSPARENT` click-through).
    /// - Resting (`!is_hovering`): exact `resting_pill_rect` (shifted by `hide_y`).
    /// - Hovering (`is_hovering`): live `expanded_pill_rect.inflate(16.0, top_inflate >= 28.0, 12.0)`
    ///   clamped to the canvas bounds so moving across expanded end-caps or magnified icon tops never
    ///   triggers premature `HTTRANSPARENT` / collapse flicker.
    pub fn current_pill_hit_rect(&self) -> DockBoundsDip {
        let rest = self.current_resting_bounds();
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            return DockBoundsDip {
                x: rest.x,
                y: self.window_size.1,
                width: 0.0,
                height: 0.0,
                radius: rest.radius,
            };
        }
        if !self.is_hovering {
            let y0 = (rest.y + self.hide_spring_y.pos).max(0.0);
            let y1 = (rest.y + self.hide_spring_y.pos + rest.height)
                .min(self.window_size.1.max(y0));
            return DockBoundsDip {
                x: rest.x,
                y: y0,
                width: rest.width,
                height: (y1 - y0).max(0.0),
                radius: rest.radius,
            };
        }
        let metrics = self.scale_metrics();
        let expanded = self.current_animated_bounds();
        let top_inflate = DOCK_HOVER_HYSTERESIS_TOP_DIP
            .max(metrics.effective_icon_dip * (self.max_scale - 1.0).max(0.0) + 6.0);
        let inflated = expanded.inflate(
            DOCK_HOVER_HYSTERESIS_X_DIP,
            top_inflate,
            DOCK_HOVER_HYSTERESIS_BOTTOM_DIP,
        );
        let x0 = inflated.x.max(0.0);
        let y0 = inflated.y.max(0.0);
        let x1 = (inflated.x + inflated.width).min(self.window_size.0.max(x0));
        let y1 = (inflated.y + inflated.height).min(self.window_size.1.max(y0));
        DockBoundsDip {
            x: x0,
            y: y0,
            width: (x1 - x0).max(0.0),
            height: (y1 - y0).max(0.0),
            radius: expanded.radius,
        }
    }

    /// Computes the exact horizontal center `anchor_x_dip` in Dock-window DIPs for any Dock slot
    /// (`0..items.len()` for apps, optional Downloads Stack, and trailing Recycle Bin), accounting
    /// for auto-shrink, slot `presence`, and live continuous integral fisheye spread.
    pub fn slot_anchor_x_dip(&self, slot_index: usize) -> f32 {
        if let Some(slot) = self.slots.get(slot_index)
            && slot.last_x1 > slot.last_x0
        {
            return slot.last_cx;
        }
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let base_cx = layout
            .centers
            .get(slot_index)
            .copied()
            .unwrap_or_else(|| layout.metrics.slot_center_x(slot_index, self.items.len()));
        let ox = self
            .slots
            .get(slot_index)
            .map_or(0.0, |slot| slot.last_offset_x);
        rest.x + base_cx + ox
    }

    /// Hit-tests `(window_x_dip, window_y_dip)` against live Dock slots (`0..items.len()` apps,
    /// optional Downloads Stack, and trailing Recycle Bin), strictly excluding departing
    /// `leaving == true` tombstones and vertical divider blank areas.
    pub fn hit_test_slot_dip(&self, window_x_dip: f32, window_y_dip: f32) -> Option<usize> {
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            return None;
        }
        let rest = self.current_resting_bounds();
        let layout = self.compute_slot_layout();
        let cur_y = rest.y + self.hide_spring_y.pos;
        let headroom = layout.metrics.effective_icon_dip * (self.max_scale - 1.0).max(0.6);
        if window_y_dip < (cur_y - headroom).max(0.0) || window_y_dip > cur_y + rest.height {
            return None;
        }
        let min_x = rest.x.min(self.current_pill_x) - 8.0;
        let max_x = (rest.x + rest.width).max(self.current_pill_x + self.current_pill_w) + 8.0;
        if window_x_dip < min_x || window_x_dip > max_x {
            return None;
        }

        let total = self.total_slot_count();
        for i in 0..total {
            if i < self.items.len() && self.is_slot_leaving(i) {
                continue;
            }
            if let Some(slot) = self.slots.get(i)
                && slot.last_x1 > slot.last_x0
                && window_x_dip >= slot.last_x0
                && window_x_dip <= slot.last_x1
            {
                return Some(i);
            }
        }
        None
    }

    /// Hit-tests `(window_x_dip, window_y_dip)` and returns the live non-leaving app's `app_id`,
    /// returning `None` for leaving tombstones, Recycle Bin, or empty space.
    pub fn hit_test_app_id_dip(&self, window_x_dip: f32, window_y_dip: f32) -> Option<&str> {
        let idx = self.hit_test_slot_dip(window_x_dip, window_y_dip)?;
        if idx < self.items.len() && !self.is_slot_leaving(idx) {
            self.items.get(idx).map(|it| it.app_id.as_str())
        } else {
            None
        }
    }
}
