//! Decoupled UI state, callback channels, and live spring motion tracks for Dock and MenuBar.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Live, LiveText, Pixels};

use crate::dock::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP,
    DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP, DOCK_CONFIG_MAX_ICON_SIZE_DIP,
    DOCK_CONFIG_MIN_ICON_SIZE_DIP, DOCK_DOT_LIGHT_LUMA_HIGH, DOCK_DOT_LIGHT_LUMA_LOW,
    DOCK_DRAG_OUT_ALPHA, DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_DRAG_THRESHOLD_DIP,
    DOCK_HOVER_HYSTERESIS_BOTTOM_DIP, DOCK_HOVER_HYSTERESIS_TOP_DIP, DOCK_HOVER_HYSTERESIS_X_DIP,
    DOCK_ICON_BASE_SIZE_DIP, DOCK_MAX_MAGNIFY_SCALE, DOCK_MAX_SCALE, DOCK_MIN_MAGNIFY_SCALE,
    DOCK_SHADOW_MARGIN_DIP, DOCK_TOOLTIP_ARROW_CLEARANCE_DIP, DOCK_TOOLTIP_GAP_DIP,
    DOCK_TOOLTIP_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockAxisSegment, DockAxisSegmentKind,
    DockFisheyeParams, DockLayoutConfig, DockScaleMetrics, compute_dock_pill_bounds_for_layout,
    compute_dock_window_height_dip, dock_hide_opacity_for_progress, dock_tooltip_capsule_width_dip,
    measure_dock_tooltip_text_dip, solve_dock_fisheye_frame,
};
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, MENUBAR_INACTIVE_FOREGROUND_ALPHA, REDUCE_MOTION_MAX_FADE_MS,
    SPRING_DOCK_ENTER, SPRING_DOCK_EXIT, SPRING_DOCK_MIGRATE_PRESENT, SPRING_DOCK_MIGRATE_RETRACT,
    SPRING_MENUBAR_FOCUS, SPRING_MENUBAR_POLARITY, SPRING_TRAY_EXPAND, SPRING_TRAY_REORDER,
    set_live2_with_motion, set_live_with_motion,
};
use crate::motion_config::{BouncePolicy, MotionConfig, should_trigger_informational_bounce};
use crate::tokens::{
    MENUBAR_HEIGHT_DIP, MENUBAR_LEFT_CLUSTER_MIN_W_DIP,
    MENUBAR_RIGHT_GUTTER_DIP, MENUBAR_SAFE_MARGIN_X_DIP, MENUBAR_STATUS_CLUSTER_W_DIP,
    MENUBAR_STATUS_CLUSTER_WITH_BATTERY_W_DIP, MENUBAR_TRAY_CHEVRON_GAP_DIP,
    MENUBAR_TRAY_CHEVRON_W_DIP, MENUBAR_TRAY_COLLAPSED_MAX, MENUBAR_TRAY_DIVIDER_SLOT_SPAN_DIP,
    MENUBAR_TRAY_ITEM_GAP_DIP, MENUBAR_TRAY_ITEM_H_DIP, MENUBAR_TRAY_ITEM_W_DIP,
    POPOVER_SHADOW_MARGIN_DIP,
};
use crate::tray_strip::{
    PendingTrayPress, TrayDragPhase, TrayDragSession, TrayPointerUpOutcome, TrayReorderCommit,
    TrayTooltipCommand, TrayTooltipFsm, TrayZone, build_tray_reorder_commit,
    compute_dual_zone_tray_geometry, compute_dual_zone_tray_geometry_ex,
    compute_tray_drag_preview_layout, compute_tray_drag_target, should_activate_tray_drag,
};

/// Hysteresis margin (DIPs) preventing Dock hover slot flicker in the gap between neighbor icons.
const DOCK_HOVER_SWITCH_HYSTERESIS_DIP: f32 = 3.0;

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
    pub is_active: bool,
    pub is_flashing: bool,
    pub unread_count: u32,
    pub icon: Pixels,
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
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            icon: Pixels::new(),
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

    /// Loads straight-alpha sRGB RGBA8 pixels into this item's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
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

    /// Loads straight-alpha sRGB RGBA8 pixels into the Downloads Stack [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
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

/// Evaluates wallpaper luminance hysteresis (`> 0.53` -> dark running dots, `<= 0.45` -> light
/// running dots) to prevent flicker near the brightness boundary.
#[inline]
pub fn next_dark_running_dots_for_luma(current_dark_dots: bool, mean_luma: f32) -> bool {
    if !mean_luma.is_finite() {
        return current_dark_dots;
    }
    if current_dark_dots {
        mean_luma > DOCK_DOT_LIGHT_LUMA_LOW
    } else {
        mean_luma > DOCK_DOT_LIGHT_LUMA_HIGH
    }
}

/// Upper luminance threshold (`> 0.56`) switching `TahoeTransparent` MenuBar text & glyphs to
/// dark ink over bright desktop wallpapers.
pub const MENUBAR_LIGHT_LUMA_HIGH: f32 = 0.56;
/// Lower luminance threshold (`<= 0.48`) switching `TahoeTransparent` MenuBar text & glyphs back
/// to white ink over dark desktop wallpapers.
pub const MENUBAR_LIGHT_LUMA_LOW: f32 = 0.48;

/// Evaluates wallpaper top-strip luminance hysteresis (`> 0.56` -> light wallpaper / dark MenuBar
/// ink, `<= 0.48` -> dark wallpaper / light MenuBar ink) to avoid boundary flicker.
#[inline]
pub fn next_light_wallpaper_top_for_luma(current_light_top: bool, mean_luma: f32) -> bool {
    if !mean_luma.is_finite() {
        return current_light_top;
    }
    if current_light_top {
        mean_luma > MENUBAR_LIGHT_LUMA_LOW
    } else {
        mean_luma > MENUBAR_LIGHT_LUMA_HIGH
    }
}

/// Live Recycle Bin state rendered at the right end of the Dock after the vertical divider.
#[derive(Clone)]
pub struct RecycleBinViewState {
    pub is_empty: bool,
    pub item_count: u64,
    pub icon: Pixels,
    pub has_icon: bool,
    pub locale: UiLocale,
}

impl Default for RecycleBinViewState {
    fn default() -> Self {
        Self {
            is_empty: true,
            item_count: 0,
            icon: Pixels::new(),
            has_icon: false,
            locale: UiLocale::default(),
        }
    }
}

impl RecycleBinViewState {
    /// Loads straight-alpha sRGB RGBA8 pixels into the Recycle Bin [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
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

/// Pads any non-square straight-alpha RGBA8 buffer (`width != height`) centered onto a square
/// `max(width, height) x max(width, height)` fully transparent canvas at its exact 1:1 original
/// aspect ratio so square icon slots never distort or clip non-square icons.
pub fn pad_straight_rgba_to_square(width: u32, height: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || width == height || expected != Some(rgba.len()) {
        return (width, height, rgba);
    }

    let side = width.max(height);
    let side_usize = side as usize;
    let row_bytes = (width as usize) * 4;
    let offset_x = ((side - width) / 2) as usize;
    let offset_y = ((side - height) / 2) as usize;

    let mut canvas = vec![0u8; side_usize * side_usize * 4];
    for y in 0..height as usize {
        let src_start = y * row_bytes;
        let dst_start = ((y + offset_y) * side_usize + offset_x) * 4;
        canvas[dst_start..dst_start + row_bytes]
            .copy_from_slice(&rgba[src_start..src_start + row_bytes]);
    }
    (side, side, canvas)
}

fn set_mipmapped_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) {
    const MAX_MIP_SIDE: u32 = 8192;
    if width == 0 || height == 0 || width > MAX_MIP_SIDE || height > MAX_MIP_SIDE {
        pixels.set(width, height, rgba);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let cache = rune::ImageCache::new(Arc::new(move || {
        let _ = tx.send(());
    }));
    cache.rgba_into(pixels, width, height, rgba);
    let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
}

/// Loads straight-alpha sRGB RGBA8 bytes into a [`Pixels`] handle, normalizing any non-square
/// icon onto a centered `max(w, h) x max(w, h)` transparent square canvas at 1:1 aspect ratio.
/// Returns `true` when `width > 0`, `height > 0`, and `rgba.len() == width * height * 4`.
pub fn load_straight_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) -> bool {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return false;
    }
    let (sq_w, sq_h, sq_rgba) = pad_straight_rgba_to_square(width, height, rgba);
    set_mipmapped_rgba(pixels, sq_w, sq_h, sq_rgba);
    true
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
/// Callback invoked when Dock pointer drag activates (`true` -> engage `SetCapture` & cancel
/// pending long-press) or ends/cancels (`false` -> release capture).
pub type DockDragCaptureCallback = Arc<dyn Fn(bool) + Send + Sync>;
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

/// Action callbacks fired by [`dock_view`](crate::dock_view).
#[derive(Clone, Default)]
pub struct DockCallbacks {
    /// Called with `app_id` when the user primary-clicks a Dock icon.
    pub on_click_app: Option<AppClickCallback>,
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
    /// Primary pointer pressed on a pinned slot; waiting to exceed `DOCK_DRAG_THRESHOLD_DIP` (`8.0 DIP`).
    Pending {
        origin_index: usize,
        app_id: String,
        press_x_dip: f32,
        press_y_dip: f32,
    },
    /// Active drag (`|dx| > 8.0 || |dy| > 8.0`): pointer captured, tooltip suppressed, icon elevated.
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
    pub fn set_items(&mut self, incoming: Vec<DockItemState>) {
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
        let pending_id = match &self.drag.phase {
            DockDragPhase::Pending { app_id, .. } => Some(app_id.clone()),
            _ => None,
        };
        if let Some(target_id) = pending_id {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned && !self.slots[i].leaving).then_some(i)
            });
            if let Some(found_idx) = found {
                let rank = self.live_pinned_rank(found_idx);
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

        let active_id = match &self.drag.phase {
            DockDragPhase::Active { app_id, .. } => Some(app_id.clone()),
            _ => None,
        };
        if let Some(target_id) = active_id {
            let found = self.items.iter().enumerate().find_map(|(i, it)| {
                (it.app_id == target_id && it.is_pinned && !self.slots[i].leaving).then_some(i)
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
                    *origin_index = (*origin_index).min(live_pinned.saturating_sub(1));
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
    fn cached_tooltip_text_size(&mut self, label: &str) -> (f32, f32) {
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
    fn auto_hide_target_y(&self) -> f32 {
        if self.auto_hidden {
            self.auto_hide_hidden_offset_y()
        } else {
            0.0
        }
    }

    #[inline]
    fn effective_hide_opacity(&self) -> f32 {
        if self.reduce_motion {
            self.hide_fade_spring.pos.clamp(0.0, 1.0)
        } else {
            let hidden_off = self.auto_hide_hidden_offset_y().max(1.0);
            dock_hide_opacity_for_progress(self.hide_spring_y.pos / hidden_off)
        }
    }

    fn sync_pill_hide_opacity_handles(&mut self) -> f32 {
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
    fn clear_hover_state_immediately(&mut self) {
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

    /// Returns whether a pinned Dock drag gesture is currently active (`> 8.0 DIP` threshold crossed).
    #[inline]
    pub fn is_dragging(&self) -> bool {
        matches!(self.drag.phase, DockDragPhase::Active { .. })
    }

    /// Returns whether a pinned Dock drag gesture is either pending threshold or actively dragging.
    #[inline]
    pub fn is_drag_pending_or_active(&self) -> bool {
        !matches!(self.drag.phase, DockDragPhase::Idle)
    }

    /// Returns whether an active pinned Dock drag is currently above the `60.0 DIP` drag-out unpin threshold.
    #[inline]
    pub fn is_drag_pending_unpin(&self) -> bool {
        matches!(
            self.drag.phase,
            DockDragPhase::Active {
                pending_unpin: true,
                ..
            }
        )
    }

    /// Returns the visual slot index currently being dragged, if an active drag is in progress.
    #[inline]
    pub fn active_drag_slot_index(&self) -> Option<usize> {
        match self.drag.phase {
            DockDragPhase::Active { current_index, .. } => Some(current_index),
            _ => None,
        }
    }

    /// Consumes the post-drag click suppression flag (returning `true` once right after an active
    /// drag completes so pointer-up does not activate or launch the dragged app).
    pub fn take_suppressed_click(&mut self) -> bool {
        if self.drag.suppress_next_click {
            self.drag.suppress_next_click = false;
            self.drag.suppressed_app_id = None;
            true
        } else {
            false
        }
    }

    /// Computes elevated top-layer overlay geometry `(slot_index, x_dip, y_dip, alpha, pending_unpin)`
    /// for the currently dragged pinned icon, or `None` when not actively dragging.
    pub fn drag_overlay_geometry(&self) -> Option<(usize, f32, f32, f32, bool)> {
        let DockDragPhase::Active {
            current_index,
            press_y_dip,
            pointer_x_dip,
            pointer_y_dip,
            grab_offset_x_dip,
            pending_unpin,
            ..
        } = self.drag.phase
        else {
            return None;
        };
        if current_index >= self.items.len() {
            return None;
        }
        let rest = self.current_resting_bounds();
        let metrics = self.scale_metrics();
        let eff = metrics.effective_icon_dip;
        let min_cx = eff * 0.5 + 8.0;
        let max_cx = (self.window_size.0 - eff * 0.5 - 8.0).max(min_cx);
        let center_x = (pointer_x_dip - grab_offset_x_dip).clamp(min_cx, max_cx);
        let overlay_x = center_x - eff * 0.5;

        let resting_icon_top = rest.y + metrics.pad_top_dip + self.hide_spring_y.pos;
        let lift_base = if self.reduce_motion { 0.0 } else { 4.0 };
        let dy_up = (pointer_y_dip - press_y_dip).min(0.0);
        // Clamp top Y >= 16.0 DIP so dragged icon + shadow stay inside the 132 DIP canvas with
        // Alpha == 0 along the outermost top 1px border (guarding `min <= max` for tiny windows).
        let overlay_y =
            (resting_icon_top - lift_base + dy_up).clamp(16.0, resting_icon_top.max(16.0));
        let alpha = if pending_unpin {
            DOCK_DRAG_OUT_ALPHA
        } else {
            1.0
        };
        Some((current_index, overlay_x, overlay_y, alpha, pending_unpin))
    }

    /// Records a primary pointer press at `(window_x_dip, window_y_dip)` as a drag candidate when
    /// it lands on a live pinned slot. Returns `true` if a pinned candidate was recorded.
    pub fn on_pointer_down_drag(&mut self, window_x_dip: f32, window_y_dip: f32) -> bool {
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        let Some(slot_index) = self.hit_test_slot_dip(window_x_dip, window_y_dip) else {
            self.drag.phase = DockDragPhase::Idle;
            return false;
        };
        self.begin_pinned_press(slot_index, window_x_dip, window_y_dip)
    }

    /// Records a primary pointer press on an already hit-tested `slot_index` as a pinned drag
    /// candidate (`Idle -> Pending`). Returns `true` only if `slot_index` is a live pinned app.
    pub fn begin_pinned_press(
        &mut self,
        slot_index: usize,
        window_x_dip: f32,
        window_y_dip: f32,
    ) -> bool {
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        if slot_index < self.items.len()
            && !self.is_slot_leaving(slot_index)
            && self.items[slot_index].is_pinned
        {
            let origin_pin = self.live_pinned_rank(slot_index);
            self.drag.phase = DockDragPhase::Pending {
                origin_index: origin_pin,
                app_id: self.items[slot_index].app_id.clone(),
                press_x_dip: window_x_dip,
                press_y_dip: window_y_dip,
            };
            true
        } else {
            self.drag.phase = DockDragPhase::Idle;
            false
        }
    }

    /// Advances the drag FSM on pointer motion `(window_x_dip, window_y_dip)`:
    /// - Enters `Active` once `|dx| > 8.0 || |dy| > 8.0`, suppressing tooltips and invoking
    ///   `on_drag_capture_changed(true)`.
    /// - Reorders strictly within the live pinned slot range (`0..pinned_count`) upon crossing
    ///   neighbor resting midpoints (without touching unpinned running apps or Recycle Bin).
    /// - Tracks upward drag-out pending removal (`pointer_y_dip < resting_pill.y - 60.0 DIP`).
    ///
    /// Returns `true` when drag mode is `Active` (consuming normal hover/fisheye/long-press).
    pub fn on_pointer_move_drag(&mut self, window_x_dip: f32, window_y_dip: f32) -> bool {
        let mut entered_active = false;
        if let DockDragPhase::Pending {
            origin_index: _,
            ref app_id,
            press_x_dip,
            press_y_dip,
        } = self.drag.phase
        {
            let dx = (window_x_dip - press_x_dip).abs();
            let dy = (window_y_dip - press_y_dip).abs();
            if dx <= DOCK_DRAG_THRESHOLD_DIP && dy <= DOCK_DRAG_THRESHOLD_DIP {
                return false;
            }
            let app_id = app_id.clone();
            let Some(cur_idx) = self.find_live_app_index(&app_id) else {
                self.drag.phase = DockDragPhase::Idle;
                return false;
            };
            if !self.items[cur_idx].is_pinned {
                self.drag.phase = DockDragPhase::Idle;
                return false;
            }
            let rest = self.current_resting_bounds();
            let layout = self.compute_slot_layout();
            let slot_cx = rest.x + layout.centers.get(cur_idx).copied().unwrap_or(0.0);
            let half_icon = layout.metrics.effective_icon_dip * 0.5;
            let grab_offset_x_dip = (press_x_dip - slot_cx).clamp(-half_icon, half_icon);
            let pending_unpin = window_y_dip < rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP;

            let origin_pin = self.live_pinned_rank(cur_idx);
            self.drag.phase = DockDragPhase::Active {
                origin_index: origin_pin,
                current_index: cur_idx,
                app_id,
                press_x_dip,
                press_y_dip,
                pointer_x_dip: window_x_dip,
                pointer_y_dip: window_y_dip,
                grab_offset_x_dip,
                pending_unpin,
            };
            self.is_hovering = false;
            self.active_cursor_x = None;
            self.active_u_c = None;
            self.hovered_index = None;
            self.tooltip_visible = false;
            self.tooltip_opacity.snap(0.0);
            self.current_tooltip_rect = None;
            self.current_tooltip_cx = None;
            self.pointer_x_in_pill = None;
            if self.reduce_motion {
                self.envelope_spring.snap(0.0);
                self.last_u_c = None;
                self.last_pointer_x_in_pill = None;
            } else {
                self.envelope_spring.retarget(0.0);
            }
            entered_active = true;
        }

        if entered_active && let Some(cb) = &self.callbacks.on_drag_capture_changed {
            cb(true);
        }

        let DockDragPhase::Active {
            mut current_index,
            ..
        } = self.drag.phase
        else {
            return false;
        };

        let rest = self.current_resting_bounds();
        let pending_unpin = window_y_dip < rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP;
        let layout = self.compute_slot_layout();

        // Collect all live pinned indices strictly within the pinned zone (never crossing into
        // unpinned running apps, the divider, or the Recycle Bin).
        let pinned_indices: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .collect();

        if let Some(mut pos) = pinned_indices.iter().position(|&i| i == current_index) {
            // Crossing right neighbor midpoints
            while pos + 1 < pinned_indices.len() {
                let next_idx = pinned_indices[pos + 1];
                let next_cx = rest.x + layout.centers.get(next_idx).copied().unwrap_or(0.0);
                let cur_cx = rest.x + layout.centers.get(current_index).copied().unwrap_or(0.0);
                if window_x_dip > next_cx {
                    self.items.swap(current_index, next_idx);
                    self.slots.swap(current_index, next_idx);
                    if self.reduce_motion {
                        self.slots[current_index].drag_shift_x = 0.0;
                    } else {
                        self.slots[current_index].drag_shift_x += next_cx - cur_cx;
                    }
                    current_index = next_idx;
                    pos += 1;
                } else {
                    break;
                }
            }
            // Crossing left neighbor midpoints
            while pos > 0 {
                let prev_idx = pinned_indices[pos - 1];
                let prev_cx = rest.x + layout.centers.get(prev_idx).copied().unwrap_or(0.0);
                let cur_cx = rest.x + layout.centers.get(current_index).copied().unwrap_or(0.0);
                if window_x_dip < prev_cx {
                    self.items.swap(current_index, prev_idx);
                    self.slots.swap(current_index, prev_idx);
                    if self.reduce_motion {
                        self.slots[current_index].drag_shift_x = 0.0;
                    } else {
                        self.slots[current_index].drag_shift_x += prev_cx - cur_cx;
                    }
                    current_index = prev_idx;
                    pos -= 1;
                } else {
                    break;
                }
            }
        }

        if let DockDragPhase::Active {
            current_index: ref mut slot_cur,
            pointer_x_dip: ref mut px,
            pointer_y_dip: ref mut py,
            pending_unpin: ref mut unpin_flag,
            ..
        } = self.drag.phase
        {
            *slot_cur = current_index;
            *px = window_x_dip;
            *py = window_y_dip;
            *unpin_flag = pending_unpin;
        }

        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
        true
    }

    fn live_pinned_rank(&self, visual_index: usize) -> usize {
        (0..visual_index.min(self.items.len()))
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .count()
    }

    /// Restores a dragged pinned item from `current_visual_idx` back to its logical live pinned
    /// rank `target_pin_rank` strictly by swapping along live pinned slots (never crossing over
    /// leaving tombstones or unpinned running apps).
    fn restore_dragged_pinned_slot_to_rank(
        &mut self,
        current_visual_idx: usize,
        target_pin_rank: usize,
    ) {
        let pinned_indices: Vec<usize> = (0..self.items.len())
            .filter(|&i| self.items[i].is_pinned && !self.is_slot_leaving(i))
            .collect();
        let Some(mut cur_pos) = pinned_indices.iter().position(|&i| i == current_visual_idx) else {
            return;
        };
        let target_pos = target_pin_rank.min(pinned_indices.len().saturating_sub(1));
        while cur_pos > target_pos {
            let a = pinned_indices[cur_pos];
            let b = pinned_indices[cur_pos - 1];
            self.items.swap(a, b);
            self.slots.swap(a, b);
            cur_pos -= 1;
        }
        while cur_pos < target_pos {
            let a = pinned_indices[cur_pos];
            let b = pinned_indices[cur_pos + 1];
            self.items.swap(a, b);
            self.slots.swap(a, b);
            cur_pos += 1;
        }
    }

    /// Completes any pending or active Dock drag on pointer-up, releasing pointer capture and
    /// emitting `on_reorder_pin` or `on_unpin_drag_out` atomically once at release.
    pub fn on_pointer_up_drag(&mut self) -> DockDragOutcome {
        let prev_phase = std::mem::replace(&mut self.drag.phase, DockDragPhase::Idle);
        match prev_phase {
            DockDragPhase::Idle | DockDragPhase::Pending { .. } => {
                self.drag.suppress_next_click = false;
                self.drag.suppressed_app_id = None;
                DockDragOutcome::NotDragged
            }
            DockDragPhase::Active {
                origin_index,
                current_index,
                app_id,
                pending_unpin,
                ..
            } => {
                self.drag.suppress_next_click = true;
                self.drag.suppressed_app_id = Some(app_id.clone());
                if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                    cb(false);
                }

                if pending_unpin {
                    // Roll back any temporary horizontal preview swap along live pinned slots so
                    // visual order matches persistent PinStore cleanly until `set_items` reflects
                    // the unpin.
                    self.restore_dragged_pinned_slot_to_rank(current_index, origin_index);
                    for slot in &mut self.slots {
                        slot.drag_shift_x = 0.0;
                    }
                    let _ = self.refresh_live_transforms();
                    self.publish_current_pill_rect();
                    self.sync_animation_active();
                    if let Some(cb) = &self.callbacks.on_unpin_drag_out {
                        cb(&app_id);
                    }
                    DockDragOutcome::Unpinned {
                        app_id,
                        origin_index,
                    }
                } else {
                    if let Some(slot) = self.slots.get_mut(current_index) {
                        slot.drag_shift_x = 0.0;
                    }
                    let _ = self.refresh_live_transforms();
                    self.publish_current_pill_rect();
                    self.sync_animation_active();

                    let from_pin = origin_index;
                    let to_pin = self.live_pinned_rank(current_index);
                    if from_pin != to_pin {
                        if let Some(cb) = &self.callbacks.on_reorder_pin {
                            cb(from_pin, to_pin, &app_id);
                        }
                        DockDragOutcome::Reordered {
                            app_id,
                            from_index: from_pin,
                            to_index: to_pin,
                        }
                    } else {
                        DockDragOutcome::CancelledOrNoOp
                    }
                }
            }
        }
    }

    /// Cancels any pending or active Dock drag (e.g. on `WM_CAPTURECHANGED`, `WM_CANCELMODE`,
    /// `Escape`, or fullscreen hide), restoring the pre-drag slot order with zero persistence writes.
    pub fn cancel_drag(&mut self) {
        let prev_phase = std::mem::replace(&mut self.drag.phase, DockDragPhase::Idle);
        self.drag.suppress_next_click = false;
        self.drag.suppressed_app_id = None;
        if let DockDragPhase::Active {
            origin_index,
            current_index,
            ..
        } = prev_phase
        {
            self.restore_dragged_pinned_slot_to_rank(current_index, origin_index);
            for slot in &mut self.slots {
                slot.drag_shift_x = 0.0;
            }
            if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                cb(false);
            }
            let _ = self.refresh_live_transforms();
            self.publish_current_pill_rect();
            self.sync_animation_active();
        }
    }

    /// Returns whether `(window_x, window_y)` in Dock-window DIPs lies inside the current Edge
    /// Hysteresis hit region (`resting_pill_rect` when unhovered; `expanded_pill_rect.inflate(16,
    /// top >= 28, 12)` while actively hovering).
    pub fn is_within_hover_envelope(&self, window_x: f32, window_y: f32) -> bool {
        self.current_pill_hit_rect().contains(window_x, window_y)
    }

    /// Starts an analytic continuous launch bounce on item `index` (used when clicking a closed
    /// Dock app), jumping cleanly until `stop_bounce(index)` or the `6.0s` cap. Suppressed when
    /// `reduce_motion` is `true`.
    pub fn trigger_launch_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: 6.0,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 20.0,
                decay: false,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Triggers an informational Dock attention bounce (`official.dock_bounce_informational_ms`,
    /// default `1000ms`), skipping if `is_foreground_app` or `reduce_motion` is true.
    pub fn trigger_informational_bounce(&mut self, index: usize, is_foreground_app: bool) {
        if self.reduce_motion
            || self.is_slot_leaving(index)
            || !should_trigger_informational_bounce(is_foreground_app)
        {
            return;
        }
        self.sync_slot_count();
        let dur_secs =
            f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0;
        let hop_period = (dur_secs * 0.5).max(0.25);
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: hop_period,
                active_hop_secs: hop_period,
                peak_dip: 18.0,
                decay: true,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Triggers a critical Dock attention bounce according to `official.dock_bounce_critical`.
    pub fn trigger_critical_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        let dur_secs = match self.motion_config.official.dock_bounce_critical {
            BouncePolicy::None => return,
            BouncePolicy::Informational => {
                f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0
            }
            BouncePolicy::ContinuousUntilActivated => f64::INFINITY,
        };
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 18.0,
                decay: dur_secs.is_finite(),
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Starts a 5-hop macOS-style attention bounce (`580 ms` gravity-sine hop + `550 ms` pause,
    /// 5 hops -> finishes cleanly with 0 idle wakeups). When Dock is hidden off-screen, ONLY this
    /// single icon hops above the bottom screen edge while the pill and running dot remain hidden.
    ///
    /// Suppressed (returns `false`) when `reduce_motion` is enabled, when `index` is out of range
    /// or leaving, or when the target app is already active foreground (`items[index].is_active`).
    pub fn start_attention_bounce(&mut self, index: usize) -> bool {
        if self.reduce_motion
            || index >= self.items.len()
            || self.is_slot_leaving(index)
            || self.items[index].is_active
        {
            return false;
        }
        self.sync_slot_count();
        let active_hop_secs =
            (f64::from(self.motion_config.measured.dock_attention_hop_ms) / 1000.0).clamp(0.25, 1.0);
        let cycle_secs = active_hop_secs + 0.55;
        let total_duration =
            f64::from(DOCK_ATTENTION_BOUNCE_HOPS.saturating_sub(1)) * cycle_secs + active_hop_secs;
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration,
                hop_period_secs: cycle_secs,
                active_hop_secs,
                peak_dip: DOCK_ATTENTION_BOUNCE_PEAK_DIP,
                decay: false,
                sine_wave: true,
                peek_above_hidden_dock: true,
            });
            let _ = self.refresh_live_transforms();
            self.sync_animation_active();
            true
        } else {
            false
        }
    }

    /// Convenience wrapper resolving `app_id` among live Dock slots and invoking
    /// [`start_attention_bounce`](Self::start_attention_bounce).
    pub fn start_attention_bounce_for_app(&mut self, app_id: &str) -> bool {
        let Some(idx) = self.find_live_app_index(app_id) else {
            return false;
        };
        self.start_attention_bounce(idx)
    }

    /// Cleanly finishes an active bounce on slot `index` at the end of its current hop (without
    /// snapping mid-air) or stops immediately if currently in the rest pause between hops.
    pub fn finish_bounce_after_current_hop(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index)
            && let Some(b) = slot.bounce_phase
        {
            slot.bounce_phase = trim_bounce_to_end_of_current_hop(b, self.clock_now);
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Convenience wrapper finishing any active bounce for `app_id` at the end of its current hop.
    pub fn finish_bounce_after_current_hop_for_app(&mut self, app_id: &str) {
        if let Some(idx) = self.find_live_app_index(app_id) {
            self.finish_bounce_after_current_hop(idx);
        }
    }

    /// Stops any active bounce animation on slot `index` (e.g., when a critical-alert app activates).
    pub fn stop_bounce(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = None;
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Returns whether any item currently has an active launch bounce animation.
    pub fn has_active_bounce(&self) -> bool {
        self.slots.iter().any(|s| s.bounce_phase.is_some())
    }

    /// Returns whether the Dock fisheye envelope, hide slide, or reduce-motion fade is still animating.
    pub fn is_pill_animating(&self) -> bool {
        !self.envelope_spring.settled
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
    }

    /// Returns whether any Dock animation (fisheye envelope, auto-hide y slide/fade, launch bounce,
    /// slot `presence` entrance/exit, or sibling drag slide) is currently active.
    pub fn is_animating(&self) -> bool {
        !self.envelope_spring.settled
            || (self.envelope_spring.pos - self.envelope_spring.target).abs() > 0.001
            || self.envelope_spring.vel.abs() > 0.001
            || !self.hide_spring_y.settled
            || !self.hide_fade_spring.settled
            || self.has_active_bounce()
            || self.has_active_presence_transitions()
            || self.has_active_drag_slide()
    }

    /// Immediately clears Dock hover & tooltip when the cursor exits the Dock surface, retargeting
    /// `envelope_spring` to `0.0` (critically damped `0.15s, zeta = 1.00`) while freezing `last_u_c`
    /// until `E` settles to `0.0` so the horizontal anchor never whips during retraction.
    /// Does not cancel an active captured drag.
    pub fn on_pointer_leave(&mut self) {
        self.is_hovering = false;
        self.active_cursor_x = None;
        self.active_u_c = None;
        self.pointer_x_in_pill = None;
        self.hovered_index = None;
        self.tooltip_visible = false;
        self.tooltip_opacity.snap(0.0);
        self.current_tooltip_rect = None;
        self.current_tooltip_cx = None;
        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        } else if self.last_u_c.is_some()
            || !self.envelope_spring.settled
            || self.envelope_spring.pos > 0.0
        {
            self.envelope_spring.retarget(0.0);
            if self.envelope_spring.settled {
                self.last_u_c = None;
                self.last_pointer_x_in_pill = None;
            }
        } else {
            self.envelope_spring.snap(0.0);
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Evaluates the 2D Edge Hysteresis state machine against a client-space DIP cursor sample:
    /// - When `!is_hovering`: activates hover strictly when `(x, y)` enters `resting_pill_rect`.
    /// - When `is_hovering`: remains active across `expanded_pill_rect.inflate(16, top >= 28, 12)`.
    ///
    /// Updates `u_c = (cursor_x - rest_left).clamp(0.0, L)` with zero spring lag, computes the
    /// exact continuous integral fisheye frame and `0ms` hard-snapped tooltip, and publishes all
    /// `Live` handles with zero view rebuilds. Returns `self.is_hovering`.
    pub fn update_hover_pointer_dip(&mut self, cursor_client_dip: Option<(f32, f32)>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && self.hide_spring_y.pos > 12.0 {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        match cursor_client_dip {
            Some((wx, wy)) if wx.is_finite() && wy.is_finite() => {
                let hit_rect = self.current_pill_hit_rect();
                if hit_rect.contains(wx, wy) {
                    self.apply_active_hover_x(wx);
                    true
                } else {
                    if self.is_hovering || self.tooltip_visible {
                        self.on_pointer_leave();
                    }
                    false
                }
            }
            _ => {
                if self.is_hovering || self.tooltip_visible {
                    self.on_pointer_leave();
                }
                false
            }
        }
    }

    fn apply_active_hover_x(&mut self, wx: f32) {
        let layout = self.compute_slot_layout();
        let (segments, total_l) = self.build_axis_segments(&layout);
        let _ = segments;
        let rest_left = self.window_size.0 * 0.5 - total_l * 0.5;
        let u_c = (wx - rest_left).clamp(0.0, total_l.max(0.0));
        let bounds = self.current_resting_bounds();
        let local_x = (wx - bounds.x).clamp(0.0, bounds.width.max(0.0));

        self.is_hovering = true;
        self.active_cursor_x = Some(wx);
        self.active_u_c = Some(u_c);
        self.last_u_c = Some(u_c);
        self.pointer_x_in_pill = Some(local_x);
        self.last_pointer_x_in_pill = Some(local_x);

        if self.reduce_motion {
            self.envelope_spring.snap(0.0);
        } else {
            self.envelope_spring.retarget(1.0);
        }
        let _ = self.refresh_live_transforms();
        self.publish_current_pill_rect();
        self.sync_animation_active();
    }

    /// Single-pass VSync frame intake for live Win32 mode:
    /// 1. Evaluates 2D Edge Hysteresis against `cursor_client_dip` (fresh `GetCursorPos + ScreenToClient`).
    /// 2. Steps critically damped fisheye envelope (`enter 0.13s / exit 0.15s, zeta = 1.00`), hide
    ///    slide, presence, drag-slide, and bounce springs by `dt_secs`.
    /// 3. Refreshes all pure `f32` `Live` handles + same-frame `0ms` hard-snapped `LiveText` tooltip
    ///    and returns updated `pill_bounds` (for post-Present `HostBackdrop`) & `hit_rect` (for `WM_NCHITTEST`).
    pub fn sample_cursor_for_frame(
        &mut self,
        cursor_client_dip: Option<(f32, f32)>,
        dt_secs: f32,
        now_secs: f64,
    ) -> DockFrameTickResult {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let _ = self.update_hover_pointer_dip(cursor_client_dip);
        let (still_animating, needs_rebuild) = self.step_animations_detailed(dt, now_secs);
        DockFrameTickResult {
            still_animating,
            needs_rebuild,
            is_hovering: self.is_hovering,
            pill_bounds: self.current_animated_bounds(),
            hit_rect: self.current_pill_hit_rect(),
        }
    }

    /// Advances Dock springs, presence transitions, sibling drag slides, and launch bounces by
    /// `dt_secs`, updates `pill_rect` and `hide_offset_y`, invokes `on_bounds_changed` (including
    /// on the final settled frame), and fires `on_animation_active` on `true <-> false` edges.
    pub fn step_animations(&mut self, dt_secs: f32) -> bool {
        let dt = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        let next_now = self.clock_now + f64::from(dt);
        self.step_animations_at(dt, next_now)
    }

    pub(crate) fn step_animations_at(&mut self, dt: f32, now: f64) -> bool {
        self.step_animations_detailed(dt, now).0
    }

    fn prune_leaving_slots_immediately(&mut self) -> bool {
        let mut pruned = false;
        let mut idx = 0usize;
        while idx < self.items.len() {
            let should_prune = self
                .slots
                .get(idx)
                .is_some_and(|slot| slot.leaving && (self.reduce_motion || slot.presence < 0.02));
            if should_prune {
                self.items.remove(idx);
                self.slots.remove(idx);
                pruned = true;
                if let Some(h) = self.hovered_index {
                    if h == idx {
                        self.hovered_index = None;
                    } else if h > idx {
                        self.hovered_index = Some(h - 1);
                    }
                }
                if let Some(d) = self.drag_drop_hover_index {
                    if d == idx {
                        self.drag_drop_hover_index = None;
                    } else if d > idx {
                        self.drag_drop_hover_index = Some(d - 1);
                    }
                }
                if let DockDragPhase::Active {
                    ref mut current_index,
                    ..
                } = self.drag.phase
                {
                    if *current_index > idx {
                        *current_index -= 1;
                    } else if *current_index == idx {
                        self.drag.phase = DockDragPhase::Idle;
                        if let Some(cb) = &self.callbacks.on_drag_capture_changed {
                            cb(false);
                        }
                    }
                }
            } else {
                idx += 1;
            }
        }
        pruned
    }

    /// Steps all animations and returns `(still_animating, needs_view_rebuild)`.
    pub(crate) fn step_animations_detailed(&mut self, dt: f32, now: f64) -> (bool, bool) {
        self.clock_now = now;
        self.sync_slot_count();

        let mut presence_changed = false;
        let app_count = self.items.len();
        let presence_factor = if dt > 0.0 {
            1.0 - (-dt * 9.0).exp()
        } else {
            0.0
        };
        for slot in self.slots.iter_mut().take(app_count) {
            let target = if slot.leaving { 0.0 } else { 1.0 };
            if self.reduce_motion {
                if slot.leaving {
                    slot.presence = 0.0;
                    presence_changed = true;
                } else if (slot.presence - 1.0).abs() > 0.0 {
                    slot.presence = 1.0;
                    presence_changed = true;
                }
            } else if slot.leaving || (slot.presence - target).abs() > 0.0 {
                let next = slot.presence + (target - slot.presence) * presence_factor;
                if slot.leaving && next < 0.02 {
                    slot.presence = 0.0;
                } else if (next - target).abs() <= 0.002 {
                    slot.presence = target;
                } else {
                    slot.presence = next.clamp(0.0, 1.0);
                }
                presence_changed = true;
            }
        }
        let prev_pinned_vis = self.last_divider_pinned_weight > 0.001;
        let prev_trailing_vis = self.last_divider_trailing_weight > 0.001;
        let pruned = self.prune_leaving_slots_immediately();

        let mut drag_slide_changed = false;
        let slide_factor = if dt > 0.0 {
            1.0 - (-dt * 18.0).exp()
        } else {
            0.0
        };
        for slot in &mut self.slots {
            if slot.drag_shift_x.abs() > 0.0 {
                if self.reduce_motion {
                    slot.drag_shift_x = 0.0;
                } else {
                    slot.drag_shift_x *= 1.0 - slide_factor;
                    if slot.drag_shift_x.abs() <= 0.15 {
                        slot.drag_shift_x = 0.0;
                    }
                }
                drag_slide_changed = true;
            }
        }

        let mut bounce_changed = false;
        for slot in &mut self.slots {
            if let Some(mut b) = slot.bounce_phase {
                bounce_changed = true;
                if self.reduce_motion {
                    slot.bounce_phase = None;
                } else {
                    let start = *b.started_at.get_or_insert(now);
                    if now - start >= b.total_duration {
                        slot.bounce_phase = None;
                    } else {
                        slot.bounce_phase = Some(b);
                    }
                }
            }
        }

        let envelope_spring_curve = if self.envelope_spring.target >= 0.5 {
            self.motion_config.dock_fisheye_enter_spring()
        } else {
            self.motion_config.dock_fisheye_exit_spring()
        };
        let moved_env = self
            .envelope_spring
            .step_with_motion(envelope_spring_curve, dt, self.reduce_motion);
        self.envelope_spring.pos = self.envelope_spring.pos.clamp(0.0, 1.0);
        let default_hide_spring = if self.auto_hidden {
            SPRING_DOCK_EXIT
        } else {
            SPRING_DOCK_ENTER
        };
        let hide_spring = self.hide_spring_override.unwrap_or(default_hide_spring);
        let moved_y = if self.reduce_motion {
            false
        } else {
            self.hide_spring_y.step(hide_spring, dt)
        };
        let moved_hide_fade = if self.reduce_motion && !self.hide_fade_spring.settled {
            let fade_secs =
                (f32::from(self.motion_config.effective_reduce_motion_fade_ms() as u16) / 1000.0)
                    .clamp(0.01, REDUCE_MOTION_MAX_FADE_MS as f32 / 1000.0);
            let moved = self
                .hide_fade_spring
                .step(rune::Spring::new(fade_secs, 0.0), dt);
            if self.hide_fade_spring.settled && self.auto_hidden {
                self.hide_spring_y.snap(self.auto_hide_hidden_offset_y());
            }
            moved
        } else {
            false
        };
        if self.hide_spring_y.settled {
            self.hide_spring_override = None;
        }
        if self.envelope_spring.settled
            && self.envelope_spring.target == 0.0
            && !self.is_hovering
        {
            self.last_u_c = None;
            self.last_pointer_x_in_pill = None;
        }

        if moved_env
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let _ = self.refresh_live_transforms();
        }
        let divider_vis_changed = (self.last_divider_pinned_weight > 0.001) != prev_pinned_vis
            || (self.last_divider_trailing_weight > 0.001) != prev_trailing_vis;
        let needs_rebuild = pruned || divider_vis_changed;

        if moved_env
            || moved_y
            || moved_hide_fade
            || bounce_changed
            || presence_changed
            || pruned
            || drag_slide_changed
        {
            let current = self.current_animated_bounds();
            self.pill_rect
                .set([current.x, current.y, current.width, current.height]);
            self.hide_offset_y.set([0.0, self.hide_spring_y.pos]);
            let force_settled_report = (moved_env && self.envelope_spring.settled)
                || (moved_y && self.hide_spring_y.settled)
                || (moved_hide_fade && self.hide_fade_spring.settled)
                || ((presence_changed || pruned) && !self.has_active_presence_transitions());
            if force_settled_report {
                self.notify_bounds_exact(current);
            } else {
                self.notify_bounds_if_changed(current);
            }
        }

        self.sync_animation_active();
        (self.is_animating(), needs_rebuild)
    }

    pub(crate) fn sync_animation_active(&mut self) {
        let active = self.is_animating();
        if active != self.last_animation_active {
            self.last_animation_active = active;
            if let Some(cb) = &self.callbacks.on_animation_active {
                cb(active);
            }
        }
    }

    /// Updates pointer hover X (in Dock-window DIPs) and drives the continuous integral fisheye
    /// envelope, per-icon subpixel bounds, divider tracking, pill rect, and `0ms` hard-snapped
    /// `LiveText` tooltip (never requires a view rebuild). Suppressed while dragging.
    pub fn set_hover_window_x(&mut self, window_x_dip: Option<f32>) -> bool {
        if self.is_dragging() {
            if self.is_hovering || self.tooltip_visible {
                self.on_pointer_leave();
            }
            return false;
        }
        if self.auto_hidden && window_x_dip.is_some() {
            return false;
        }
        match window_x_dip {
            Some(wx) if wx.is_finite() => {
                self.apply_active_hover_x(wx);
                false
            }
            _ => {
                self.on_pointer_leave();
                false
            }
        }
    }

    pub(crate) fn sync_slot_count(&mut self) {
        let total_slots = self.total_slot_count();
        if self.slots.len() < total_slots {
            self.slots
                .resize_with(total_slots, DockMotionSlot::default);
        } else if self.slots.len() > total_slots {
            self.slots.truncate(total_slots);
        }
    }

    /// Builds the seamless continuous resting axis `u in [0, L]` (pinned apps, Divider 1,
    /// recent/running apps, Divider 2, optional Downloads Stack, Recycle Bin) and returns
    /// `(segments, total_rest_span_l)`.
    pub(crate) fn build_axis_segments(&self, layout: &DockSlotLayout) -> (Vec<DockAxisSegment>, f32) {
        let metrics = layout.metrics;
        let app_count = self.items.len();
        let slot_unit = metrics.effective_icon_dip + metrics.icon_gap_dip;
        let div_unit = metrics.divider_slot_span_dip();
        let mut segments = Vec::with_capacity(self.total_slot_count() + 2);
        let mut total_l = 0.0_f32;

        for i in 0..app_count {
            if layout.pinned_divider_before_idx == Some(i) && layout.pinned_divider_weight > 0.001 {
                let span = div_unit * layout.pinned_divider_weight;
                segments.push(DockAxisSegment {
                    kind: DockAxisSegmentKind::Divider { id: 0 },
                    rest_span_dip: span,
                    presence: layout.pinned_divider_weight,
                    leaving: false,
                });
                total_l += span;
            }
            let p = self.slot_presence(i);
            let span = slot_unit * p;
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Icon { slot_index: i },
                rest_span_dip: span,
                presence: p,
                leaving: self.is_slot_leaving(i),
            });
            total_l += span;
        }

        if app_count > 0 && layout.trailing_divider_weight > 0.001 {
            let span = div_unit * layout.trailing_divider_weight;
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Divider { id: 1 },
                rest_span_dip: span,
                presence: layout.trailing_divider_weight,
                leaving: false,
            });
            total_l += span;
        }

        if let Some(dl_idx) = self.downloads_stack_slot_index() {
            segments.push(DockAxisSegment {
                kind: DockAxisSegmentKind::Icon { slot_index: dl_idx },
                rest_span_dip: slot_unit,
                presence: 1.0,
                leaving: false,
            });
            total_l += slot_unit;
        }

        let trash_idx = self.recycle_bin_slot_index();
        segments.push(DockAxisSegment {
            kind: DockAxisSegmentKind::Icon {
                slot_index: trash_idx,
            },
            rest_span_dip: slot_unit,
            presence: 1.0,
            leaving: false,
        });
        total_l += slot_unit;

        (segments, total_l)
    }

    /// Evaluates the Apple continuous analytical integral fisheye geometry in pure `f32` subpixel
    /// coordinates and latches all `Live` handles (`pill_rect`, dividers, per-slot `icon_pos`,
    /// `scale`, `dot_rect`, `dot_opacity`, `icon_opacity`, and same-frame `0ms` hard-snapped
    /// `LiveText` tooltip) with zero `.round()` quantization and zero view rebuilds.
    pub(crate) fn refresh_live_transforms(&mut self) -> bool {
        self.sync_slot_count();
        let app_count = self.items.len();
        let layout = self.compute_slot_layout();
        let metrics = layout.metrics;
        let bounds = self.current_resting_bounds();
        let (segments, total_l) = self.build_axis_segments(&layout);

        let effective_u_c = if self.is_dragging() {
            None
        } else {
            self.active_u_c.or(self.last_u_c)
        };
        let alpha = if self.reduce_motion || self.is_dragging() {
            0.0
        } else {
            self.envelope_spring.pos.clamp(0.0, 1.0)
        };

        let mut params = DockFisheyeParams::from_metrics(&metrics, self.max_scale, bounds.y);
        // Preserve >= DOCK_SHADOW_MARGIN_DIP transparent outer margin on crowded auto-shrunk
        // canvases via a layout-constant damping factor (independent of `u_c`, so zero-slip and
        // far-end stasis invariants remain exact).
        let max_possible_extra = params.max_extra_scale * params.radius_dip;
        let avail_extra = (self.window_size.0
            - DOCK_SHADOW_MARGIN_DIP * 2.0
            - (total_l + 2.0 * params.end_cap_pad_x_dip))
            .max(0.0);
        if max_possible_extra > avail_extra && max_possible_extra > 1e-4 {
            let damp = (avail_extra / max_possible_extra).clamp(0.0, 1.0);
            params.max_extra_scale *= damp;
        }

        let solved = solve_dock_fisheye_frame(
            self.window_size.0,
            &segments,
            &params,
            effective_u_c,
            alpha,
        );

        let hide_y = self.hide_spring_y.pos;
        self.current_pill_x = solved.pill_left;
        self.current_pill_w = (solved.pill_right - solved.pill_left).max(0.0);
        self.pill_rect.set([
            self.current_pill_x,
            bounds.y + hide_y,
            self.current_pill_w,
            bounds.height,
        ]);

        self.last_divider_pinned_weight = if layout.pinned_divider_before_idx.is_some() {
            layout.pinned_divider_weight
        } else {
            0.0
        };
        self.last_divider_trailing_weight = if app_count > 0 {
            layout.trailing_divider_weight
        } else {
            0.0
        };
        let hide_alpha = self.sync_pill_hide_opacity_handles();

        for div in &solved.dividers {
            let rect = [div.x, div.y + hide_y, div.width, div.height];
            if div.id == 0 {
                self.divider_pinned_rect.set(rect);
            } else {
                self.divider_trailing_rect.set(rect);
            }
        }

        let eff = metrics.effective_icon_dip;
        let rest_icon_top = bounds.y + metrics.pad_top_dip;
        let current_icon_top = rest_icon_top + hide_y;
        let icon_bottom_y = rest_icon_top + eff;
        let screen_bottom = self.window_size.1;
        let hidden_slide_active = hide_y > 1.0;

        for solved_slot in &solved.slots {
            let i = solved_slot.slot_index;
            let Some(slot) = self.slots.get_mut(i) else {
                continue;
            };
            let mut single_icon_hidden_peek = false;
            let bounce_y = if self.reduce_motion || slot.leaving {
                0.0
            } else {
                slot.bounce_phase.map_or(0.0, |b| {
                    let hidden_peek = b.peek_above_hidden_dock && hidden_slide_active;
                    let Some(start) = b.started_at else {
                        if hidden_peek {
                            single_icon_hidden_peek = true;
                            let edge_align = (screen_bottom + 2.0 - current_icon_top).min(0.0);
                            return edge_align - 8.0;
                        }
                        return -3.0;
                    };
                    let elapsed = (self.clock_now - start).max(0.0);
                    if elapsed >= b.total_duration {
                        0.0
                    } else {
                        let envelope = if b.decay && b.total_duration.is_finite() {
                            let phase = (elapsed / b.total_duration).clamp(0.0, 1.0) as f32;
                            (1.0 - phase).powf(1.25)
                        } else {
                            1.0
                        };
                        let period = b.hop_period_secs.max(0.1);
                        let active_hop = b.active_hop_secs.clamp(0.05, period);
                        let in_cycle = elapsed % period;
                        if in_cycle >= active_hop {
                            0.0
                        } else {
                            let u = (in_cycle / active_hop) as f32;
                            let hop = if b.sine_wave {
                                (std::f32::consts::PI * u).sin()
                            } else {
                                4.0 * u * (1.0 - u)
                            };
                            if hidden_peek && hop > 0.005 {
                                single_icon_hidden_peek = true;
                                let edge_align =
                                    (screen_bottom + 2.0 - current_icon_top).min(0.0);
                                let peek_arch =
                                    (eff + DOCK_ATTENTION_BOUNCE_PEAK_DIP) * hop;
                                edge_align - peek_arch
                            } else {
                                -b.peak_dip * envelope * hop
                            }
                        }
                    }
                })
            };

            let slot_alpha = if i < app_count {
                solved_slot.presence
            } else {
                1.0
            };
            let icon_alpha = if single_icon_hidden_peek {
                slot_alpha
            } else {
                slot_alpha * hide_alpha
            };
            let dot_alpha = slot_alpha * hide_alpha;
            let draw_scale = solved_slot.k * slot_alpha;
            let cx = solved_slot.cx + slot.drag_shift_x;
            let rest_cx = bounds.x
                + layout
                    .centers
                    .get(i)
                    .copied()
                    .unwrap_or_else(|| metrics.slot_center_x(i, app_count));
            let total_ox = cx - rest_cx;

            // With `.origin(0.5, 1.0)` on an `eff x eff` box at `icon_pos`, scaling by `draw_scale`
            // lands the icon strictly at `[cx - 0.5 * size_i, icon_bottom_y - size_i + bounce_y + hide_y]`.
            let icon_pos = [cx - 0.5 * eff, icon_bottom_y - eff + bounce_y + hide_y];
            let dot_rect = [
                cx - 0.5 * metrics.dot_size_dip,
                solved_slot.dot_y + hide_y,
                metrics.dot_size_dip,
                metrics.dot_size_dip,
            ];

            slot.scale.set(draw_scale);
            slot.icon_pos.set(icon_pos);
            slot.dot_rect.set(dot_rect);
            slot.dot_opacity.set(dot_alpha);
            slot.icon_opacity.set(icon_alpha);
            slot.offset_x.set([total_ox, 0.0]);
            slot.icon_lift.set([0.0, bounce_y]);
            slot.opacity.set(slot_alpha);

            slot.last_cx = cx;
            slot.last_x0 = solved_slot.x0 + slot.drag_shift_x;
            slot.last_x1 = solved_slot.x1 + slot.drag_shift_x;
            slot.last_scale = draw_scale;
            slot.last_icon_size = solved_slot.icon_size;
            slot.last_icon_y = solved_slot.icon_y + bounce_y + hide_y;
            slot.last_offset_x = total_ox;
            slot.last_icon_lift_y = bounce_y;
            slot.last_icon_opacity = icon_alpha;
        }

        // Same-frame `0ms` Hard-Snap Tooltip directly from the just-solved active slot!
        let dl_idx = self.downloads_stack_slot_index();
        let trash_idx = self.recycle_bin_slot_index();
        if self.is_hovering && !self.auto_hidden && !self.is_dragging() {
            let cursor_x = self
                .active_cursor_x
                .unwrap_or(solved.rest_left + solved.u_c);
            let active = solved
                .active_slot_for_cursor_x(cursor_x, self.hovered_index, DOCK_HOVER_SWITCH_HYSTERESIS_DIP)
                .copied();
            if let Some(active_slot) = active {
                let idx = active_slot.slot_index;
                self.hovered_index = Some(idx);
                let maybe_title = if idx < app_count {
                    self.items.get(idx).map(|item| item.title.clone())
                } else if dl_idx == Some(idx) {
                    Some(self.downloads_stack.tooltip_text_for(self.locale))
                } else if idx == trash_idx {
                    Some(self.recycle_bin.tooltip_text_for(self.locale))
                } else {
                    None
                };
                if let Some(title) = maybe_title {
                    let (text_w, text_h) = self.cached_tooltip_text_size(&title);
                    let tooltip_w = dock_tooltip_capsule_width_dip(text_w);
                    let min_x = 8.0_f32;
                    let max_x = (self.window_size.0 - tooltip_w - 8.0).max(min_x);
                    let tooltip_x = (active_slot.cx - tooltip_w * 0.5).clamp(min_x, max_x);

                    let active_top_y = icon_bottom_y + hide_y - active_slot.icon_size;
                    let envelope_peak_top_y = icon_bottom_y + hide_y
                        - eff * (1.0 + alpha * params.max_extra_scale);
                    let anchor_top_y = active_top_y.min(envelope_peak_top_y);
                    let tooltip_y = (anchor_top_y
                        - DOCK_TOOLTIP_GAP_DIP
                        - DOCK_TOOLTIP_ARROW_CLEARANCE_DIP
                        - DOCK_TOOLTIP_HEIGHT_DIP)
                        .max(8.0);

                    let label_x = tooltip_x + (tooltip_w - text_w) * 0.5;
                    let label_y = tooltip_y + (DOCK_TOOLTIP_HEIGHT_DIP - text_h) * 0.5;

                    if self.tooltip_label != title {
                        self.tooltip_label = title;
                        self.tooltip_live_text.set(self.tooltip_label.as_str());
                    }
                    let cap_rect = [tooltip_x, tooltip_y, tooltip_w, DOCK_TOOLTIP_HEIGHT_DIP];
                    self.tooltip_rect.snap(cap_rect);
                    self.tooltip_label_rect
                        .snap([label_x, label_y, text_w + 2.0, text_h + 2.0]);
                    self.tooltip_opacity.snap(1.0);
                    self.tooltip_visible = true;
                    self.current_tooltip_rect = Some(cap_rect);
                    self.current_tooltip_cx = Some(tooltip_x + tooltip_w * 0.5);
                } else {
                    self.tooltip_opacity.snap(0.0);
                    self.tooltip_visible = false;
                    self.current_tooltip_rect = None;
                    self.current_tooltip_cx = None;
                }
            } else {
                self.hovered_index = None;
                self.tooltip_opacity.snap(0.0);
                self.tooltip_visible = false;
                self.current_tooltip_rect = None;
                self.current_tooltip_cx = None;
            }
        } else {
            self.tooltip_opacity.snap(0.0);
            self.tooltip_visible = false;
            self.current_tooltip_rect = None;
            self.current_tooltip_cx = None;
        }

        if let Some((_, ox, oy, alpha_ov, _)) = self.drag_overlay_geometry() {
            self.drag_overlay_offset.snap([ox, oy]);
            self.drag_overlay_opacity.snap(alpha_ov);
        }

        false
    }

    pub(crate) fn publish_current_pill_rect(&mut self) {
        let current = self.current_animated_bounds();
        self.pill_rect
            .set([current.x, current.y, current.width, current.height]);
        self.hide_offset_y.set([0.0, self.hide_spring_y.pos]);
        self.notify_bounds_if_changed(current);
    }

    pub(crate) fn notify_bounds_exact(&mut self, bounds: DockBoundsDip) {
        if self.last_reported_bounds != Some(bounds) {
            self.last_reported_bounds = Some(bounds);
            if let Some(cb) = &self.callbacks.on_bounds_changed {
                cb(bounds);
            }
        }
    }

    pub(crate) fn notify_bounds_if_changed(&mut self, bounds: DockBoundsDip) {
        let changed = self.last_reported_bounds.is_none_or(|prev| {
            (prev.x - bounds.x).abs() > 0.01
                || (prev.y - bounds.y).abs() > 0.01
                || (prev.width - bounds.width).abs() > 0.01
                || (prev.height - bounds.height).abs() > 0.01
                || (prev.radius - bounds.radius).abs() > 0.05
        });
        if changed {
            self.last_reported_bounds = Some(bounds);
            if let Some(cb) = &self.callbacks.on_bounds_changed {
                cb(bounds);
            }
        }
    }
}

fn trim_bounce_to_end_of_current_hop(mut b: BounceState, now: f64) -> Option<BounceState> {
    let start = b.started_at?;
    let elapsed = (now - start).max(0.0);
    if elapsed >= b.total_duration {
        return None;
    }
    let cycle = b.hop_period_secs.max(0.1);
    let active_hop = b.active_hop_secs.clamp(0.05, cycle);
    let hop_idx = (elapsed / cycle).floor();
    let in_cycle = elapsed - hop_idx * cycle;
    if in_cycle >= active_hop {
        return None;
    }
    b.total_duration = b.total_duration.min(hop_idx * cycle + active_hop);
    Some(b)
}

/// Frame poll hook for `DockState` — steps critically damped `SPRING_DOCK_ENVELOPE_ENTER`
/// (`T = 0.13s, zeta = 1.00`) / `SPRING_DOCK_ENVELOPE_EXIT` (`T = 0.15s, zeta = 1.00`),
/// asymmetric hide springs (`SPRING_DOCK_ENTER` / critically damped `SPRING_DOCK_EXIT`),
/// slot `presence` entrance/exit transitions, sibling drag slides, and launch/attention bounces.
/// Stops requesting wakeups cleanly once settled so idle renders emit 0 Present calls.
pub fn dock_poll(s: &mut DockState, now: f64, tx: &mut rune::Tx) -> bool {
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);
    let step_dt = dt;

    let (still_animating, needs_rebuild) = s.step_animations_detailed(step_dt, now);
    if needs_rebuild {
        // Presence & tombstone layout changes are already smoothly interpolated per-frame;
        // apply layout directly without stacking Rune's secondary layout spring so settling
        // immediately reaches 0 idle wakeups with zero double-easing.
        tx.instant();
    }
    if still_animating {
        if !needs_rebuild {
            tx.live_only();
        }
        tx.wake_at(now + 1.0 / 120.0);
    } else {
        s.last_poll_now = None;
    }
    needs_rebuild
}

/// Single-entry VSync frame poll hook for Win32/DComp hosts (`shell-app`).
///
/// Enables external cursor sampling (disabling high-frequency `WM_MOUSEMOVE` hover writes inside
/// `dock_view`), samples the latest Dock-client cursor coordinates once for the frame, evaluates
/// edge hysteresis + continuous analytical integral fisheye + `0ms` hard-snapped Tooltip in pure
/// `f32`, and returns `true` ONLY when structural view rebuild is required (`false` on all hover,
/// fisheye, and Tooltip updates).
pub fn dock_poll_with_cursor(
    s: &mut DockState,
    cursor_client_dip: Option<(f32, f32)>,
    now: f64,
    tx: &mut rune::Tx,
) -> bool {
    s.set_external_cursor_sampling(true);
    let dt = s
        .last_poll_now
        .map_or(0.0, |prev| (now - prev).clamp(0.0, 0.05) as f32);
    s.last_poll_now = Some(now);

    let res = s.sample_cursor_for_frame(cursor_client_dip, dt, now);
    if res.needs_rebuild {
        tx.instant();
    }
    if res.still_animating {
        if !res.needs_rebuild {
            tx.live_only();
        }
        tx.wake_at(now + 1.0 / 120.0);
    } else {
        s.last_poll_now = None;
    }
    res.needs_rebuild
}

/// Which MenuBar button currently owns an open popover (used to render the active highlight pill).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuBarTriggerKind {
    AppleMenu,
    WindowMenu,
    WorkspaceMenu,
    Network,
    ControlCenter,
    Clock,
}

/// Popover trigger payload emitted by MenuBar buttons, carrying the exact horizontal anchor
/// (`anchor_x_dip`) measured from Rune layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuBarPopoverTrigger {
    AppleMenu { anchor_x_dip: f32 },
    WindowMenu { anchor_x_dip: f32 },
    WorkspaceMenu { anchor_x_dip: f32 },
    Network { anchor_x_dip: f32 },
    ControlCenter { anchor_x_dip: f32 },
    Clock { anchor_x_dip: f32 },
}

impl MenuBarPopoverTrigger {
    /// Returns the trigger kind corresponding to this payload.
    pub fn kind(self) -> MenuBarTriggerKind {
        match self {
            Self::AppleMenu { .. } => MenuBarTriggerKind::AppleMenu,
            Self::WindowMenu { .. } => MenuBarTriggerKind::WindowMenu,
            Self::WorkspaceMenu { .. } => MenuBarTriggerKind::WorkspaceMenu,
            Self::Network { .. } => MenuBarTriggerKind::Network,
            Self::ControlCenter { .. } => MenuBarTriggerKind::ControlCenter,
            Self::Clock { .. } => MenuBarTriggerKind::Clock,
        }
    }

    /// Returns the horizontal anchor center in MenuBar-window DIPs.
    pub fn anchor_x_dip(self) -> f32 {
        match self {
            Self::AppleMenu { anchor_x_dip }
            | Self::WindowMenu { anchor_x_dip }
            | Self::WorkspaceMenu { anchor_x_dip }
            | Self::Network { anchor_x_dip }
            | Self::ControlCenter { anchor_x_dip }
            | Self::Clock { anchor_x_dip } => anchor_x_dip,
        }
    }
}

/// Pointer click event forwarded from a MenuBar System Tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClickEvent {
    LeftClick,
    DoubleClick,
    RightClick,
}

/// Canonical pixel hash representing an intentional transparent blank blink-off frame or a
/// `1200 ms` Ghost-Hold blank frame (no image primitive drawn, fixed slot width preserved).
pub const BLANK_FRAME_HASH: u64 = 0;

/// Runtime Windows System Tray slot identity `(owner_hwnd, u_id)`.
pub type TrayRuntimeKey = (isize, u32);

/// Cache key for bounded per-slot `rune::Pixels` tray icon texture reuse.
///
/// Uses `(owner_hwnd, u_id)` whenever a live HWND is present (`hwnd != 0`), falling back to the
/// entry's string ID only for registry-only / synthetic entries without an HWND.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TraySlotCacheKey {
    Runtime(isize, u32),
    FallbackId(String),
}

impl TraySlotCacheKey {
    /// Builds a runtime cache key from `(owner_hwnd, u_id)` when `hwnd != 0`, or falls back to `id`.
    #[inline]
    pub fn from_runtime_or_id(runtime_id: TrayRuntimeKey, id: &str) -> Self {
        if runtime_id.0 != 0 {
            Self::Runtime(runtime_id.0, runtime_id.1)
        } else {
            Self::FallbackId(id.to_string())
        }
    }
}

#[derive(Clone, Debug)]
struct TrayPixelCacheEntry {
    pixels: Pixels,
    has_icon: bool,
    frame_revision: u64,
    frame_hash: u64,
    is_blank_frame: bool,
}

/// Bounded per-slot `rune::Pixels` texture cache for real-time System Tray icons.
///
/// Enforces the zero-VRAM-leak invariant across continuous blinking (`7,200+` toggles/hour):
/// - Never freezes the first frame permanently by static `stable_key`; updates immediately whenever
///   `(frame_revision, frame_hash, is_blank_frame)` changes.
/// - Reuses **one** `rune::Pixels` handle per active [`TraySlotCacheKey`], overwriting pixels
///   in-place (`load_straight_rgba` -> `rune::ImageCache::rgba_into` -> `generation += 1` + in-place
///   `ImageAtlas` rect overwrite via `staging.write_texture_rect`).
/// - Skips pixel uploads on blank frames while keeping the slot's `Pixels` handle warm so
///   `Visible -> Blank -> Visible` cycles never allocate new atlas slots.
/// - Evicts removed slots immediately via [`Self::retain_active`], allowing Rune's
///   `ImageAtlas::end_frame` to free their shelf rectangles once the handle drops.
#[derive(Clone, Debug, Default)]
pub struct TrayPixelCache {
    entries: HashMap<TraySlotCacheKey, TrayPixelCacheEntry>,
    upload_count: u64,
}

impl TrayPixelCache {
    /// Creates an empty bounded tray pixel cache.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently cached active tray slots (strictly `<= active_slots`).
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no tray slots are cached.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total number of non-blank in-place pixel uploads performed across this cache's lifetime.
    #[inline]
    pub fn upload_count(&self) -> u64 {
        self.upload_count
    }

    /// Returns the latest `frame_revision` recorded for `key`, if cached.
    #[inline]
    pub fn slot_revision(&self, key: &TraySlotCacheKey) -> Option<u64> {
        self.entries.get(key).map(|e| e.frame_revision)
    }

    /// Returns the latest `frame_hash` recorded for `key`, if cached.
    #[inline]
    pub fn slot_frame_hash(&self, key: &TraySlotCacheKey) -> Option<u64> {
        self.entries.get(key).map(|e| e.frame_hash)
    }

    /// Returns `(pixels_id, generation)` of the cached [`Pixels`] handle for `key`, if present.
    #[inline]
    pub fn slot_pixels_signature(&self, key: &TraySlotCacheKey) -> Option<(u64, u64)> {
        self.entries.get(key).map(|e| e.pixels.signature())
    }

    /// Synchronizes `key` against `(frame_revision, frame_hash, is_blank_frame)`, calling
    /// `provide_straight_rgba` **only** when a non-blank frame actually changed and needs an
    /// in-place [`Pixels`] overwrite.
    ///
    /// Returns `(pixels_handle, has_icon)`.
    pub fn sync_slot_lazy(
        &mut self,
        key: TraySlotCacheKey,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        provide_straight_rgba: impl FnOnce() -> Option<(u32, u32, Vec<u8>)>,
    ) -> (Pixels, bool) {
        let effective_hash = if is_blank_frame {
            BLANK_FRAME_HASH
        } else {
            frame_hash
        };
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.frame_revision == frame_revision
                && entry.frame_hash == effective_hash
                && entry.is_blank_frame == is_blank_frame
            {
                return (entry.pixels.clone(), entry.has_icon);
            }
            entry.frame_revision = frame_revision;
            entry.frame_hash = effective_hash;
            entry.is_blank_frame = is_blank_frame;
            if !is_blank_frame {
                if let Some((w, h, rgba)) = provide_straight_rgba() {
                    let ok = load_straight_rgba(&entry.pixels, w, h, rgba);
                    entry.has_icon = ok;
                    if ok {
                        self.upload_count = self.upload_count.saturating_add(1);
                    }
                } else {
                    entry.has_icon = false;
                }
            }
            return (entry.pixels.clone(), entry.has_icon);
        }

        let pixels = Pixels::new();
        let has_icon = if is_blank_frame {
            false
        } else if let Some((w, h, rgba)) = provide_straight_rgba() {
            let ok = load_straight_rgba(&pixels, w, h, rgba);
            if ok {
                self.upload_count = self.upload_count.saturating_add(1);
            }
            ok
        } else {
            false
        };
        self.entries.insert(
            key,
            TrayPixelCacheEntry {
                pixels: pixels.clone(),
                has_icon,
                frame_revision,
                frame_hash: effective_hash,
                is_blank_frame,
            },
        );
        (pixels, has_icon)
    }

    /// Eager convenience wrapper around [`Self::sync_slot_lazy`].
    #[inline]
    pub fn sync_slot(
        &mut self,
        key: TraySlotCacheKey,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        straight_rgba: Option<(u32, u32, Vec<u8>)>,
    ) -> (Pixels, bool) {
        self.sync_slot_lazy(key, frame_revision, frame_hash, is_blank_frame, || {
            straight_rgba
        })
    }

    /// Immediately evicts any cached slot not present in `active_keys`, dropping its [`Pixels`]
    /// handle so Rune reclaims its atlas slot on the next `ImageAtlas::end_frame`.
    pub fn retain_active(&mut self, active_keys: &HashSet<TraySlotCacheKey>) {
        if !self.entries.is_empty() {
            self.entries.retain(|k, _| active_keys.contains(k));
        }
    }

    /// Immediately removes and drops the cached slot for `key`, returning `true` if present.
    #[inline]
    pub fn remove(&mut self, key: &TraySlotCacheKey) -> bool {
        self.entries.remove(key).is_some()
    }
}

/// One live Windows System Tray icon item rendered in the right-side MenuBar strip.
#[derive(Clone)]
pub struct TrayIconViewItem {
    pub id: String,
    pub tooltip: String,
    pub icon: Pixels,
    pub has_icon: bool,
    pub is_promoted: bool,
    /// Runtime slot identity `(owner_hwnd, u_id)` (`(0, 0)` for synthetic/registry-only items).
    pub runtime_id: TrayRuntimeKey,
    /// Monotonic visual frame revision incremented strictly when `frame_hash` changes.
    pub frame_revision: u64,
    /// Fast 64-bit pixel hash of the active frame (`BLANK_FRAME_HASH == 0` when blank).
    pub frame_hash: u64,
    /// `true` for intentional transparent blink-off frames and `1200 ms` Ghost-Hold frames:
    /// skips both the `pixels_fit` image primitive and monogram fallback while preserving the
    /// fixed slot box (`0.0 px` horizontal jitter).
    pub is_blank_frame: bool,
    /// `true` while unread blink detection is active (`>= 2` switches in `1.6 s`; cleared after
    /// `2.2 s` idle or user click).
    pub is_blinking: bool,
}

impl TrayIconViewItem {
    /// Creates a tray icon item with no bitmap populated yet (renders a clean monogram badge).
    pub fn new(id: impl Into<String>, tooltip: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            tooltip: tooltip.into(),
            icon: Pixels::new(),
            has_icon: false,
            is_promoted: false,
            runtime_id: (0, 0),
            frame_revision: 0,
            frame_hash: BLANK_FRAME_HASH,
            is_blank_frame: false,
            is_blinking: false,
        }
    }

    /// Marks this tray icon as promoted (`NotifyIconSettings::IsPromoted == 1`).
    pub fn with_promoted(mut self, promoted: bool) -> Self {
        self.is_promoted = promoted;
        self
    }

    /// Attaches the Win32 runtime slot identity `(owner_hwnd, u_id)`.
    pub fn with_runtime_id(mut self, runtime_id: TrayRuntimeKey) -> Self {
        self.runtime_id = runtime_id;
        self
    }

    /// Sets the real-time frame metadata (`frame_revision`, `frame_hash`, `is_blank_frame`, `is_blinking`).
    pub fn with_frame_state(
        mut self,
        frame_revision: u64,
        frame_hash: u64,
        is_blank_frame: bool,
        is_blinking: bool,
    ) -> Self {
        self.frame_revision = frame_revision;
        self.frame_hash = if is_blank_frame {
            BLANK_FRAME_HASH
        } else {
            frame_hash
        };
        self.is_blank_frame = is_blank_frame;
        self.is_blinking = is_blinking;
        self
    }

    /// Marks this slot as currently rendering an intentional transparent blank / Ghost-Hold frame.
    pub fn with_blank_frame(mut self, is_blank_frame: bool) -> Self {
        self.is_blank_frame = is_blank_frame;
        if is_blank_frame {
            self.frame_hash = BLANK_FRAME_HASH;
        }
        self
    }

    /// Sets whether unread blink detection is currently active for this tray icon.
    pub fn with_blinking(mut self, is_blinking: bool) -> Self {
        self.is_blinking = is_blinking;
        self
    }

    /// Returns `true` when this slot must render an empty transparent fixed-width box (skipping
    /// both `pixels_fit` and monogram fallback).
    #[inline]
    pub fn is_effectively_blank(&self) -> bool {
        self.is_blank_frame
    }

    /// Transitions this item in-place to an intentional blank / Ghost-Hold frame while preserving
    /// its underlying [`Pixels`] handle for zero-allocation recovery on the next visible frame.
    pub fn set_blank_frame(&mut self, frame_revision: u64) {
        self.frame_revision = frame_revision;
        self.frame_hash = BLANK_FRAME_HASH;
        self.is_blank_frame = true;
    }

    /// Updates this item's [`Pixels`] handle in-place with a visible straight-alpha RGBA8 frame.
    pub fn set_visible_rgba_frame(
        &mut self,
        frame_revision: u64,
        frame_hash: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) {
        self.frame_revision = frame_revision;
        self.frame_hash = frame_hash;
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
            self.is_blank_frame = false;
        }
    }

    /// Creates a tray icon item with straight-alpha sRGB RGBA8 icon pixels loaded into [`Pixels`].
    pub fn with_straight_rgba(
        id: impl Into<String>,
        tooltip: impl Into<String>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Self {
        let mut item = Self::new(id, tooltip);
        item.set_straight_rgba(width, height, rgba);
        item
    }

    /// Loads straight-alpha sRGB RGBA8 pixels into this tray item's [`Pixels`] handle.
    pub fn set_straight_rgba(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        if load_straight_rgba(&self.icon, width, height, rgba) {
            self.has_icon = true;
            self.is_blank_frame = false;
        }
    }
}

/// Semantic shell action commands emitted by MenuBar, Control Center, Volume HUD, Dock,
/// and Option-alternate menus for consumption by `shell-app` and `shell-win32`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    ToggleDoNotDisturb,
    ToggleReduceMotion,
    ShowVolumeHud { level: u8, muted: bool },
    HideVolumeHud,
    CloseAllWindows { app_id: Option<String> },
    MinimizeAllWindows { app_id: Option<String> },
    ForceQuitApp { app_id: Option<String> },
    HideOtherApps { target_app_id: Option<String> },
    OpenSystemInfo,
    LockScreen { skip_confirm: bool },
    Sleep { skip_confirm: bool },
    Restart { skip_confirm: bool },
    ShutDown { skip_confirm: bool },
}

impl ShellAction {
    /// Parses a canonical menu action ID (taking `option_alt_held` into account) into a typed
    /// [`ShellAction`] when applicable.
    pub fn from_menu_action_id(action_id: &str, option_alt_held: bool) -> Option<Self> {
        if let Some(app_id) = action_id.strip_prefix("dock:close_all:") {
            return Some(Self::CloseAllWindows {
                app_id: Some(app_id.to_string()),
            });
        }
        if let Some(app_id) = action_id.strip_prefix("dock:force_quit:") {
            return Some(Self::ForceQuitApp {
                app_id: Some(app_id.to_string()),
            });
        }
        if let Some(app_id) = action_id.strip_prefix("dock:hide_others:") {
            return Some(Self::HideOtherApps {
                target_app_id: Some(app_id.to_string()),
            });
        }
        match action_id {
            "apple:system_info" => Some(Self::OpenSystemInfo),
            "apple:about" if option_alt_held => Some(Self::OpenSystemInfo),
            "apple:lock_direct" => Some(Self::LockScreen { skip_confirm: true }),
            "apple:lock" => Some(Self::LockScreen {
                skip_confirm: option_alt_held,
            }),
            "apple:sleep_direct" => Some(Self::Sleep { skip_confirm: true }),
            "apple:sleep" => Some(Self::Sleep {
                skip_confirm: option_alt_held,
            }),
            "apple:restart_direct" => Some(Self::Restart { skip_confirm: true }),
            "apple:restart" => Some(Self::Restart {
                skip_confirm: option_alt_held,
            }),
            "apple:shutdown_direct" => Some(Self::ShutDown { skip_confirm: true }),
            "apple:shutdown" => Some(Self::ShutDown {
                skip_confirm: option_alt_held,
            }),
            "win:close_all" => Some(Self::CloseAllWindows { app_id: None }),
            "win:close" if option_alt_held => Some(Self::CloseAllWindows { app_id: None }),
            "win:minimize_all" => Some(Self::MinimizeAllWindows { app_id: None }),
            "win:minimize" if option_alt_held => Some(Self::MinimizeAllWindows { app_id: None }),
            "win:force_quit" => Some(Self::ForceQuitApp { app_id: None }),
            "dock:hide_others" => Some(Self::HideOtherApps {
                target_app_id: None,
            }),
            "dock:force_quit" => Some(Self::ForceQuitApp { app_id: None }),
            "cc:toggle_dnd" => Some(Self::ToggleDoNotDisturb),
            "cc:toggle_reduce_motion" => Some(Self::ToggleReduceMotion),
            _ => None,
        }
    }
}

/// Snapshot of the Tahoe top-right mini Volume HUD overlay state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VolumeHudState {
    pub visible: bool,
    pub level: u8,
    pub muted: bool,
    pub deadline_ms: u64,
    pub opacity: f32,
}

impl Default for VolumeHudState {
    fn default() -> Self {
        Self {
            visible: false,
            level: 0,
            muted: false,
            deadline_ms: 0,
            opacity: 0.0,
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::DOCK_MIN_ICON_SIZE_DIP;

    #[test]
    fn dock_bounds_preserve_unrounded_f32_subpixels_at_fractional_scales() {
        for s in [1.0_f32, 1.25, 1.5, 1.75] {
            let items = (0..5)
                .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
                .collect();
            let mut state = DockState::new(
                items,
                DockCallbacks::default(),
                (819.2, DOCK_WINDOW_HEIGHT_DIP),
            );
            state.set_pixel_scale(s);

            let rest = state.current_resting_bounds();
            let rest_center = rest.x + rest.width * 0.5;
            assert!(
                (rest_center - 819.2 * 0.5).abs() < 1e-4,
                "resting pill center must remain exact pure f32 at scale={s}: {rest_center}"
            );

            // Moving cursor by a fractional 0.13 DIP step must produce smooth subpixel motion
            // without any integer/device-pixel staircasing.
            let x0 = rest.x + rest.width * 0.35;
            state.set_hover_window_x(Some(x0));
            state.snap_fisheye_envelope(1.0);
            let b0 = state.current_animated_bounds();

            state.set_hover_window_x(Some(x0 + 0.13));
            let b1 = state.current_animated_bounds();
            let dx = (b1.x - b0.x).abs();
            let dw = (b1.width - b0.width).abs();
            assert!(
                dx + dw > 1e-5 && dx + dw < 0.25,
                "subpixel 0.13 DIP pointer move must advance smoothly without pixel staircasing at scale={s}: dx={dx}, dw={dw}"
            );
        }
    }

    #[test]
    fn dock_launch_bounce_survives_idle_clock_gap_and_stops_cleanly() {
        let items = vec![DockItemState::new("notepad", "Notepad")];
        let mut state = DockState::new(
            items,
            DockCallbacks::default(),
            (600.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        // Simulate prior animations at clock_now = 10.0, then a 30s idle 0-FPS gap.
        assert!(!state.step_animations_at(1.0 / 60.0, 10.0));
        state.trigger_launch_bounce(0);
        assert!(state.has_active_bounce());

        // First poll frame after idle gap lands at now = 40.0 -> must anchor lazily, NOT expire!
        assert!(state.step_animations_at(1.0 / 60.0, 40.0));
        assert!(state.has_active_bounce());
        assert!(state.step_animations_at(1.0 / 60.0, 40.18));
        assert!(state.has_active_bounce());
        let lift_y = state.slots[0].icon_lift.get()[1];
        assert!(
            lift_y < -5.0,
            "expected visible upward parabolic launch bounce after idle gap, got lift_y={lift_y}"
        );

        state.stop_bounce(0);
        assert!(!state.has_active_bounce());
        assert!((state.slots[0].icon_lift.get()[1]).abs() < 1e-4);
    }

    #[test]
    fn menubar_collapsing_tray_overflow_clears_unpromoted_screen_rects() {
        use std::sync::Mutex;

        let cleared = Arc::new(Mutex::new(Vec::new()));
        let cleared_cb = Arc::clone(&cleared);
        let mut state = MenuBarState {
            tray_items: vec![
                TrayIconViewItem::new("promoted:wechat", "WeChat").with_promoted(true),
                TrayIconViewItem::new("overflow:todesk", "ToDesk").with_promoted(false),
            ],
            tray_expanded: true,
            ..MenuBarState::default()
        };
        state.callbacks.on_tray_rect = Some(Arc::new(move |id_opt, rect| {
            if let Some(id) = id_opt {
                cleared_cb.lock().unwrap().push((id.to_string(), rect));
            }
        }));
        state
            .tray_rects
            .insert("promoted:wechat".into(), [1200.0, 2.0, 24.0, 24.0]);
        state
            .tray_rects
            .insert("overflow:todesk".into(), [1160.0, 2.0, 24.0, 24.0]);
        state.tray_anchors.insert("promoted:wechat".into(), 1212.0);
        state.tray_anchors.insert("overflow:todesk".into(), 1172.0);

        // Collapse expanded tray -> unpromoted rect must be purged and reported as `[0.0; 4]`
        // while promoted icon rect remains intact!
        let _ = state.toggle_tray_expanded(1.0);
        assert!(!state.tray_expanded);
        assert!(state.tray_rects.contains_key("promoted:wechat"));
        assert!(!state.tray_rects.contains_key("overflow:todesk"));
        assert!(!state.tray_anchors.contains_key("overflow:todesk"));

        let events = cleared.lock().unwrap().clone();
        assert_eq!(events, vec![("overflow:todesk".to_string(), [0.0; 4])]);
    }

    #[test]
    fn menubar_wallpaper_polarity_transitions_smoothly_and_snaps_under_reduce_motion() {
        let static_light = MenuBarState {
            light_wallpaper_top: true,
            ..Default::default()
        };
        assert_eq!(static_light.effective_light_wallpaper_blend(), 1.0);
        assert!(!static_light.polarity_animating());

        let mut rt = rune::Runtime::new(
            MenuBarState {
                active_app_name: "Finder".into(),
                ..Default::default()
            },
            crate::menubar::menubar_view,
            (1280.0, 28.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        assert!(
            !rt.frame(1.0 / 60.0),
            "settled MenuBar must emit 0 idle wakeups"
        );

        // Runtime flip from dark wallpaper to bright wallpaper arms ~280ms smooth interpolation.
        rt.update(|st, tx| {
            assert!(st.update_wallpaper_top_contrast_for_luma(0.85));
            assert!(st.polarity_animating());
            tx.wake_after(std::time::Duration::ZERO);
        });
        for _ in 0..7 {
            rt.frame(1.0 / 60.0);
        }
        let mid_blend = rt.state.effective_light_wallpaper_blend();
        assert!(
            (0.20..=0.80).contains(&mid_blend),
            "mid-transition blend should be smooth intermediate value, got {mid_blend}"
        );
        assert!(rt.state.polarity_animating());

        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.effective_light_wallpaper_blend(), 1.0);
        assert!(!rt.state.polarity_animating());
        assert!(
            !rt.frame(1.0 / 60.0),
            "after polarity settles MenuBar must return to 0 idle wakeups"
        );

        // Under Reduce Motion, flipping back snaps immediately with zero transition frames.
        rt.update(|st, _| {
            st.reduce_motion = true;
            assert!(!st.update_wallpaper_top_contrast_for_luma(0.10));
        });
        assert!(!rt.state.polarity_animating());
        assert_eq!(rt.state.effective_light_wallpaper_blend(), 0.0);
    }

    #[test]
    fn dock_presence_entrance_exit_converges_to_zero_wakeups_and_excludes_leaving_hits() {
        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let mut p1 = DockItemState::new("p1", "Notes");
        p1.is_pinned = true;

        let state = DockState::new(
            vec![p0.clone(), p1.clone()],
            DockCallbacks::default(),
            (900.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        assert!(!state.is_animating());

        let mut rt = rune::Runtime::new(
            state,
            crate::dock::dock_view,
            (900.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(dock_poll);
        rt.frame(0.0);
        assert!(!rt.frame(1.0 / 60.0), "settled dock must emit 0 idle wakeups");

        // Launch a new unpinned app -> starts at presence == 0.0 without displacing pinned indices.
        let mut u0 = DockItemState::new("u0", "Calculator");
        u0.is_pinned = false;
        u0.is_running = true;
        rt.update(|s, _| s.set_items(vec![p0.clone(), p1.clone(), u0.clone()]));
        assert_eq!(rt.state.items[0].app_id, "p0");
        assert_eq!(rt.state.items[1].app_id, "p1");
        assert_eq!(rt.state.slot_presence(0), 1.0);
        assert_eq!(rt.state.slot_presence(1), 1.0);
        assert_eq!(rt.state.slot_presence(2), 0.0);
        assert!(!rt.state.is_slot_leaving(2));
        assert!(rt.state.is_animating());

        // Step smoothly until settled.
        let mut mid_seen = false;
        for _ in 0..180 {
            rt.frame(1.0 / 60.0);
            let p = rt.state.slot_presence(2);
            if p > 0.1 && p < 0.9 {
                mid_seen = true;
            }
            if !rt.state.is_animating() {
                break;
            }
        }
        assert!(mid_seen, "expected intermediate presence animation frames");
        assert_eq!(rt.state.slot_presence(2), 1.0);
        assert!(!rt.state.is_animating());
        assert_eq!(rt.wake_deadline(), None);
        // Allow Rune's 100ms `STATIC_SCALE_SETTLE` debounce for `live_scale` crisp rasterization
        // to finalize, then verify exact 0 idle wakeups!
        for _ in 0..10 {
            if !rt.frame(1.0 / 60.0) {
                break;
            }
        }
        assert!(
            !rt.frame(1.0 / 60.0),
            "settled entrance transition must return to 0 idle wakeups"
        );

        // Close unpinned app -> retained in-place as `leaving = true` tombstone and excluded from hit-testing.
        rt.update(|s, _| s.set_items(vec![p0.clone(), p1.clone()]));
        assert_eq!(rt.state.items.len(), 3);
        assert_eq!(rt.state.live_item_count(), 2);
        assert!(rt.state.is_slot_leaving(2));
        assert!(rt.state.is_animating());

        // Leaving slot must be ignored by drop highlight, hover, and click hit-tests.
        let leaving_x = rt.state.slot_anchor_x_dip(2);
        let rest_y = rt.state.current_resting_bounds().y + 24.0;
        assert_ne!(rt.state.hit_test_slot_dip(leaving_x, rest_y), Some(2));
        assert_ne!(rt.state.hit_test_app_id_dip(leaving_x, rest_y), Some("u0"));
        rt.state.set_drag_drop_hover_index(Some(2));
        assert_eq!(rt.state.drag_drop_hover_index, None);
        rt.state.set_hover_window_x(Some(leaving_x));
        assert_ne!(rt.state.hovered_index, Some(2));
        rt.state.on_pointer_leave();
        rt.state.snap_fisheye_envelope(0.0);

        // Advance until leaving tombstone falls below 0.02 and is pruned.
        for _ in 0..180 {
            rt.frame(1.0 / 60.0);
            if !rt.state.is_animating() {
                break;
            }
        }
        assert_eq!(rt.state.items.len(), 2, "leaving tombstone must be pruned once < 0.02");
        assert!(!rt.state.is_animating());
        for _ in 0..10 {
            if !rt.frame(1.0 / 60.0) {
                break;
            }
        }
        assert!(
            !rt.frame(1.0 / 60.0),
            "settled exit transition must return to 0 idle wakeups"
        );
    }

    #[test]
    fn dock_presence_reduce_motion_snaps_instantly_without_intermediate_frames() {
        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        let mut u0 = DockItemState::new("u0", "Terminal");
        u0.is_pinned = false;
        u0.is_running = true;

        let mut state = DockState::new(
            vec![p0.clone()],
            DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_reduce_motion(true);

        state.set_items(vec![p0.clone(), u0]);
        assert_eq!(state.items.len(), 2);
        assert_eq!(state.slot_presence(1), 1.0);
        assert!(!state.is_slot_leaving(1));
        assert!(!state.is_animating());

        state.set_items(vec![p0]);
        assert_eq!(state.items.len(), 1, "Reduce Motion must remove departing slot immediately");
        assert!(!state.is_animating());
    }

    #[test]
    fn dock_drag_threshold_clamping_swap_cancel_and_click_arbitration() {
        use std::sync::Mutex;

        let captures = Arc::new(Mutex::new(Vec::<bool>::new()));
        let captures_cb = Arc::clone(&captures);
        let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
        let reorders_cb = Arc::clone(&reorders);
        let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
        let unpins_cb = Arc::clone(&unpins);

        let make_item = |id: &str, pinned: bool, running: bool| {
            let mut it = DockItemState::new(id, id);
            it.is_pinned = pinned;
            it.is_running = running;
            it
        };
        let items = vec![
            make_item("p0", true, true),
            make_item("p1", true, true),
            make_item("p2", true, false),
            make_item("u0", false, true),
            make_item("u1", false, true),
        ];

        let mut state = DockState::new(
            items,
            DockCallbacks {
                on_drag_capture_changed: Some(Arc::new(move |active| {
                    captures_cb.lock().unwrap().push(active);
                })),
                on_reorder_pin: Some(Arc::new(move |from, to, id| {
                    reorders_cb.lock().unwrap().push((from, to, id.to_string()));
                })),
                on_unpin_drag_out: Some(Arc::new(move |id| {
                    unpins_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
            (900.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let rest = state.current_resting_bounds();
        let mid_y = rest.y + 30.0;
        let p0_x = state.slot_anchor_x_dip(0);

        // 1. Movement <= 8.0 DIP MUST NOT enter drag mode -> normal click preserved.
        assert!(state.on_pointer_down_drag(p0_x, mid_y));
        assert!(!state.on_pointer_move_drag(p0_x + 8.0, mid_y));
        assert!(!state.is_dragging());
        assert!(captures.lock().unwrap().is_empty());
        assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::NotDragged);
        assert!(!state.take_suppressed_click());

        // 2. Movement > 8.0 DIP activates drag, suppresses tooltip, swaps across pinned midpoints,
        //    and clamps strictly within 0..pinned_count (never touching u0, u1, or Trash).
        state.set_hover_window_x(Some(p0_x));
        assert!(state.is_tooltip_visible());

        assert!(state.on_pointer_down_drag(p0_x, mid_y));
        assert!(state.on_pointer_move_drag(p0_x + 9.0, mid_y));
        assert!(state.is_dragging());
        assert!(!state.is_tooltip_visible(), "tooltip must stay suppressed during drag");
        assert_eq!(*captures.lock().unwrap(), vec![true]);

        // Drag far right past unpinned u1 & Recycle Bin -> clamps strictly at index 2 (pinned_count - 1).
        let trash_x = state.slot_anchor_x_dip(5);
        assert!(state.on_pointer_move_drag(trash_x + 30.0, mid_y));
        assert_eq!(state.active_drag_slot_index(), Some(2));
        let ids: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p2", "p0", "u0", "u1"]);
        // Zero mid-drag persistence calls.
        assert!(reorders.lock().unwrap().is_empty());

        // Release commits single atomic reorder callback & suppresses synthetic click activation.
        let outcome = state.on_pointer_up_drag();
        assert_eq!(
            outcome,
            DockDragOutcome::Reordered {
                app_id: "p0".to_string(),
                from_index: 0,
                to_index: 2,
            }
        );
        assert_eq!(*captures.lock().unwrap(), vec![true, false]);
        assert_eq!(*reorders.lock().unwrap(), vec![(0, 2, "p0".to_string())]);
        assert!(unpins.lock().unwrap().is_empty());
        assert!(
            state.take_suppressed_click(),
            "releasing an active drag must suppress click activation"
        );

        // Step smooth sibling drag-slide animations to settle cleanly back to 0.0 before next drag.
        for _ in 0..60 {
            if !state.step_animations(1.0 / 60.0) {
                break;
            }
        }
        assert!(!state.is_animating());

        // 3. Cancelling a mid-drag gesture restores pre-drag order with zero persistence writes.
        reorders.lock().unwrap().clear();
        let new_p1_x = state.slot_anchor_x_dip(0); // p1 is now at slot 0
        let new_p2_x = state.slot_anchor_x_dip(1);
        assert!(state.on_pointer_down_drag(new_p1_x, mid_y));
        assert!(state.on_pointer_move_drag(new_p2_x + 12.0, mid_y));
        assert_eq!(state.items[1].app_id, "p1");
        state.cancel_drag();
        assert!(!state.is_dragging());
        assert_eq!(state.items[0].app_id, "p1");
        assert_eq!(state.items[1].app_id, "p2");
        assert!(reorders.lock().unwrap().is_empty());

        // 4. Unpinned running apps cannot initiate pinned drag.
        let u0_x = state.slot_anchor_x_dip(3);
        assert!(!state.on_pointer_down_drag(u0_x, mid_y));
        assert!(!state.is_drag_pending_or_active());
    }

    #[test]
    fn dock_drag_out_threshold_opacity_cancel_unpin_and_reduce_motion_snap() {
        use std::sync::Mutex;

        let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
        let unpins_cb = Arc::clone(&unpins);

        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let mut p1 = DockItemState::new("p1", "Safari");
        p1.is_pinned = true;
        p1.is_running = true;

        let mut state = DockState::new(
            vec![p0, p1],
            DockCallbacks {
                on_unpin_drag_out: Some(Arc::new(move |id| {
                    unpins_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let rest = state.current_resting_bounds();
        let mid_y = rest.y + 30.0;
        let p1_x = state.slot_anchor_x_dip(1);

        // Drag above `rest.y - 60.0 DIP` -> pending_unpin == true, alpha == 0.45.
        assert!(state.on_pointer_down_drag(p1_x, mid_y));
        assert!(state.on_pointer_move_drag(p1_x, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 5.0));
        assert!(state.is_drag_pending_unpin());
        let (_, _, _, alpha, pending) = state.drag_overlay_geometry().expect("overlay");
        assert!(pending);
        assert!((alpha - DOCK_DRAG_OUT_ALPHA).abs() < 1e-4);

        // Returning below threshold restores full opacity and cancels unpin on release.
        assert!(state.on_pointer_move_drag(p1_x, rest.y - 30.0));
        assert!(!state.is_drag_pending_unpin());
        let (_, _, _, alpha_back, pending_back) = state.drag_overlay_geometry().expect("overlay");
        assert!(!pending_back);
        assert!((alpha_back - 1.0).abs() < 1e-4);
        assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::CancelledOrNoOp);
        assert!(unpins.lock().unwrap().is_empty());

        // Dragging above threshold and releasing triggers unpin.
        assert!(state.on_pointer_down_drag(p1_x, mid_y));
        assert!(state.on_pointer_move_drag(p1_x, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 10.0));
        assert_eq!(
            state.on_pointer_up_drag(),
            DockDragOutcome::Unpinned {
                app_id: "p1".to_string(),
                origin_index: 1,
            }
        );
        assert_eq!(*unpins.lock().unwrap(), vec!["p1".to_string()]);

        // Reduce Motion: sibling icons snap immediately without horizontal slide offset.
        state.set_reduce_motion(true);
        let p0_x = state.slot_anchor_x_dip(0);
        let p1_x_now = state.slot_anchor_x_dip(1);
        assert!(state.on_pointer_down_drag(p0_x, mid_y));
        assert!(state.on_pointer_move_drag(p1_x_now + 6.0, mid_y));
        assert_eq!(state.items[0].app_id, "p1");
        assert_eq!(state.items[1].app_id, "p0");
        assert_eq!(state.slots[0].drag_shift_x, 0.0);
        assert!(!state.is_animating());
    }

    #[test]
    fn dock_drag_set_items_preserves_multi_unpinned_order_and_in_flight_pinned_preview() {
        let make_item = |id: &str, pinned: bool, running: bool| {
            let mut it = DockItemState::new(id, id);
            it.is_pinned = pinned;
            it.is_running = running;
            it
        };
        let items = vec![
            make_item("p0", true, true),
            make_item("p1", true, true),
            make_item("p2", true, false),
            make_item("u0", false, true),
            make_item("u1", false, true),
            make_item("u2", false, true),
            make_item("u3", false, true),
        ];
        let mut state = DockState::new(
            items,
            DockCallbacks::default(),
            (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let rest = state.current_resting_bounds();
        let mid_y = rest.y + 30.0;
        let p0_x = state.slot_anchor_x_dip(0);
        let p2_x = state.slot_anchor_x_dip(2);

        // Drag p0 right to slot 2 -> live preview order [p1, p2, p0, u0, u1, u2, u3].
        assert!(state.on_pointer_down_drag(p0_x, mid_y));
        assert!(state.on_pointer_move_drag(p2_x + 12.0, mid_y));
        let ids_before: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
        assert_eq!(ids_before, vec!["p1", "p2", "p0", "u0", "u1", "u2", "u3"]);

        // Background WindowTracker refresh arrives mid-drag with original PinStore order + a new u4.
        let mut refreshed = vec![
            make_item("p0", true, true),
            make_item("p1", true, true),
            make_item("p2", true, true),
            make_item("u0", false, true),
            make_item("u1", false, true),
            make_item("u2", false, true),
            make_item("u3", false, true),
            make_item("u4", false, true),
        ];
        refreshed[0].unread_count = 5;
        state.set_items(refreshed);

        let ids_after: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
        assert_eq!(
            ids_after,
            vec!["p1", "p2", "p0", "u0", "u1", "u2", "u3", "u4"],
            "mid-drag set_items must preserve pinned preview AND exact unpinned first_seen_seq order"
        );
        assert_eq!(state.items[2].unread_count, 5);
        assert_eq!(state.active_drag_slot_index(), Some(2));
    }

    #[test]
    fn dock_drag_tombstone_prune_mid_drag_cancel_and_pending_unpin_rollback() {
        use std::sync::Mutex;

        let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
        let reorders_cb = Arc::clone(&reorders);
        let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
        let unpins_cb = Arc::clone(&unpins);

        let make_item = |id: &str, pinned: bool, running: bool| {
            let mut it = DockItemState::new(id, id);
            it.is_pinned = pinned;
            it.is_running = running;
            it
        };

        // 1. Leading leaving tombstone at index 0 is pruned mid-drag -> reorder reports exact live
        //    pinned indices (from_index = 0, to_index = 1) with zero index drift or panic.
        let mut state = DockState::new(
            vec![
                make_item("departing", true, false),
                make_item("p0", true, true),
                make_item("p1", true, true),
                make_item("p2", true, false),
                make_item("u0", false, true),
            ],
            DockCallbacks {
                on_reorder_pin: Some(Arc::new(move |from, to, id| {
                    reorders_cb.lock().unwrap().push((from, to, id.to_string()));
                })),
                on_unpin_drag_out: Some(Arc::new(move |id| {
                    unpins_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
            (900.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_items(vec![
            make_item("p0", true, true),
            make_item("p1", true, true),
            make_item("p2", true, false),
            make_item("u0", false, true),
        ]);
        assert!(state.is_slot_leaving(0), "departing item should stay as leading tombstone");
        assert_eq!(state.items[1].app_id, "p0");

        let rest = state.current_resting_bounds();
        let mid_y = rest.y + 30.0;
        let p0_x = state.slot_anchor_x_dip(1);
        let p1_x = state.slot_anchor_x_dip(2);
        assert!(state.on_pointer_down_drag(p0_x, mid_y));
        assert!(state.on_pointer_move_drag(p1_x + 10.0, mid_y));
        assert_eq!(state.active_drag_slot_index(), Some(2));

        // Step animations mid-drag until leading tombstone falls below 0.02 and is pruned!
        for _ in 0..120 {
            state.step_animations(1.0 / 60.0);
            if !state.is_slot_leaving(0) {
                break;
            }
        }
        assert_eq!(state.items.len(), 4);
        assert_eq!(state.active_drag_slot_index(), Some(1));
        assert_eq!(state.items[1].app_id, "p0");

        let outcome = state.on_pointer_up_drag();
        assert_eq!(
            outcome,
            DockDragOutcome::Reordered {
                app_id: "p0".to_string(),
                from_index: 0,
                to_index: 1,
            }
        );
        assert_eq!(*reorders.lock().unwrap(), vec![(0, 1, "p0".to_string())]);

        // 2. Leading tombstone present during cancel_drag -> restores live pinned order without
        //    touching the leaving tombstone or unpinned apps.
        reorders.lock().unwrap().clear();
        state.set_items(vec![
            make_item("p0", true, true),
            make_item("p2", true, false),
            make_item("u0", false, true),
        ]);
        assert!(state.is_slot_leaving(0), "p1 at index 0 should be leaving tombstone");
        let p0_x2 = state.slot_anchor_x_dip(1);
        let p2_x2 = state.slot_anchor_x_dip(2);
        assert!(state.on_pointer_down_drag(p0_x2, mid_y));
        assert!(state.on_pointer_move_drag(p2_x2 + 10.0, mid_y));
        assert_eq!(state.items[2].app_id, "p0");
        state.cancel_drag();
        assert!(state.is_slot_leaving(0), "tombstone must remain untouched on cancel_drag");
        assert_eq!(state.items[1].app_id, "p0");
        assert_eq!(state.items[2].app_id, "p2");
        assert_eq!(state.items[3].app_id, "u0");
        assert!(reorders.lock().unwrap().is_empty());

        // Settle tombstone cleanly.
        for _ in 0..120 {
            if !state.step_animations(1.0 / 60.0) {
                break;
            }
        }
        assert_eq!(state.items.len(), 3);

        // 3. pending_unpin release rolls back any temporary horizontal swap before firing unpin.
        let p0_x3 = state.slot_anchor_x_dip(0);
        let p2_x3 = state.slot_anchor_x_dip(1);
        assert!(state.on_pointer_down_drag(p0_x3, mid_y));
        assert!(state.on_pointer_move_drag(p2_x3 + 10.0, mid_y));
        assert_eq!(state.items[1].app_id, "p0");
        assert!(state.on_pointer_move_drag(p2_x3 + 10.0, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 10.0));
        assert!(state.is_drag_pending_unpin());
        let unpin_outcome = state.on_pointer_up_drag();
        assert_eq!(
            unpin_outcome,
            DockDragOutcome::Unpinned {
                app_id: "p0".to_string(),
                origin_index: 0,
            }
        );
        let rolled_back: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
        assert_eq!(
            rolled_back,
            vec!["p0", "p2", "u0"],
            "pending_unpin release must roll back temporary horizontal preview swap"
        );
        assert_eq!(*unpins.lock().unwrap(), vec!["p0".to_string()]);
        assert!(reorders.lock().unwrap().is_empty());
    }

    #[test]
    fn dock_scale_metrics_respects_explicit_monitor_width_over_bucketed_window_width() {
        let items: Vec<DockItemState> = (0..10)
            .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
            .collect();
        // Bucketed window width momentarily smaller than 10-app resting pill (~575 DIP),
        // while explicit monitor width is 1920 DIP -> must NOT prematurely auto-shrink!
        let mut state = DockState::new(
            items,
            DockCallbacks::default(),
            (512.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_monitor_width_dip(1920.0);
        assert!(!state.scale_metrics().is_shrunk);
        assert_eq!(state.effective_icon_dip(), DOCK_ICON_BASE_SIZE_DIP);

        // When monitor width itself is narrow (e.g. 520 DIP), auto-shrink engages strictly against monitor_width_dip.
        state.set_monitor_width_dip(520.0);
        assert!(state.scale_metrics().is_shrunk);
        assert!(state.effective_icon_dip() < DOCK_ICON_BASE_SIZE_DIP);
        assert!(state.effective_icon_dip() >= DOCK_MIN_ICON_SIZE_DIP);
    }

    #[test]
    fn dock_p1_three_zones_dual_dividers_downloads_stack_and_drop_rejection() {
        use std::sync::Mutex;

        let dl_clicks = Arc::new(Mutex::new(Vec::<bool>::new()));
        let dl_clicks_cb = Arc::clone(&dl_clicks);

        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let mut p1 = DockItemState::new("p1", "Notes");
        p1.is_pinned = true;
        let r0 = DockItemState::new_recent("r0", "Paint");
        assert!(r0.is_recent());
        let mut u0 = DockItemState::new("u0", "Calculator");
        u0.is_running = true;

        let mut state = DockState::new(
            vec![p0, p1, r0, u0],
            DockCallbacks {
                on_downloads_stack_click: Some(Arc::new(move |is_right, _x| {
                    dl_clicks_cb.lock().unwrap().push(is_right);
                })),
                ..Default::default()
            },
            (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));

        assert_eq!(state.downloads_stack_slot_index(), Some(4));
        assert_eq!(state.recycle_bin_slot_index(), 5);
        assert_eq!(state.total_slot_count(), 6);
        assert_eq!(state.layout_config().divider_count(4), 2);
        assert!(state.is_slot_recent(2));
        assert!(!state.is_slot_recent(0));

        // File drops MUST be accepted on live app slots & Recycle Bin, and strictly rejected on Downloads Stack.
        assert!(state.accepts_file_drop_at_slot(0));
        assert!(state.accepts_file_drop_at_slot(5));
        assert!(!state.accepts_file_drop_at_slot(4));
        state.set_drag_drop_hover_index(Some(4));
        assert_eq!(state.drag_drop_hover_index, None);
        state.set_drag_drop_hover_index(Some(5));
        assert_eq!(state.drag_drop_hover_index, Some(5));

        // Downloads Stack cannot initiate pinned drag-reorder.
        let dl_x = state.slot_anchor_x_dip(4);
        let mid_y = state.current_resting_bounds().y + 30.0;
        assert!(!state.on_pointer_down_drag(dl_x, mid_y));
        assert!(!state.is_drag_pending_or_active());

        // Render in Rune runtime: verify BOTH dividers, Downloads Stack button, and left/right click callbacks.
        let mut rt = rune::Runtime::new(
            state,
            crate::dock::dock_view,
            (1000.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.presented("dock-divider-pinned").is_some());
        assert!(rt.presented("dock-divider").is_some());
        assert!(rt.presented("dock-btn-downloads-stack").is_some());
        assert!(rt.presented("dock-btn-recycle-bin").is_some());

        let (bx, by) = rt.find("dock-btn-downloads-stack").expect("dl btn");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(1.0 / 60.0);
        rt.secondary_down(bx, by);
        rt.secondary_up(bx, by);
        rt.frame(1.0 / 60.0);
        assert_eq!(*dl_clicks.lock().unwrap(), vec![false, true]);

        // Disabling Downloads Stack removes its slot cleanly without touching pinned apps or Trash.
        rt.update(|s, tx| {
            s.set_downloads_stack_enabled(false);
            tx.instant();
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.downloads_stack_slot_index(), None);
        assert_eq!(rt.state.recycle_bin_slot_index(), 4);
        assert!(rt.find("dock-btn-downloads-stack").is_none());
        assert!(rt.presented("dock-btn-downloads-stack").is_none());
        assert!(rt.presented("dock-btn-recycle-bin").is_some());
    }

    #[test]
    fn dock_p1_recent_app_promotes_in_place_without_slot_jump_or_fade_pop() {
        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let r0 = DockItemState::new_recent("r0", "Notepad");
        let r1 = DockItemState::new_recent("r1", "Paint");

        let mut state = DockState::new(
            vec![p0.clone(), r0.clone(), r1.clone()],
            DockCallbacks::default(),
            (900.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        assert!(!state.items[1].is_running);
        assert_eq!(state.slot_presence(1), 1.0);

        // Promote r0 in place via `set_items` (same app_id, now is_running = true).
        let mut r0_running = r0;
        r0_running.is_running = true;
        state.set_items(vec![p0, r0_running, r1]);
        assert_eq!(state.items.len(), 3);
        assert_eq!(state.items[1].app_id, "r0");
        assert!(state.items[1].is_running);
        assert_eq!(
            state.slot_presence(1),
            1.0,
            "in-place Recent -> Running promotion must keep presence == 1.0 without fade-in pop"
        );
        assert!(!state.is_animating());
    }

    #[test]
    fn dock_p1_sizing_magnify_1_0_and_running_dot_luma_hysteresis() {
        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let mut p1 = DockItemState::new("p1", "Notes");
        p1.is_pinned = true;
        p1.is_running = true;

        let mut state = DockState::new(
            vec![p0, p1],
            DockCallbacks::default(),
            (1000.0, 220.0),
        );

        // Configurable size 32..=72 DIP + dynamic window height formula.
        state.set_base_icon_size_dip(72.0);
        state.set_max_scale(1.48);
        assert_eq!(state.effective_icon_dip(), 72.0);
        assert!((state.current_pill_height_dip() - 92.0).abs() < 1e-4);
        assert!(
            (state.recommended_window_height_dip() - compute_dock_window_height_dip(72.0, 1.48))
                .abs()
                < 1e-3
        );

        state.set_base_icon_size_dip(32.0);
        state.set_max_scale(1.0);
        assert_eq!(state.effective_icon_dip(), 32.0);
        assert!((state.current_pill_height_dip() - 52.0).abs() < 1e-4);
        assert!((state.recommended_window_height_dip() - 128.0).abs() < 1e-3);

        // Hovering at max_scale = 1.0 keeps icons at 1.0x with zero capsule expansion while tooltip still appears.
        let rest_w = state.current_resting_bounds().width;
        let p0_x = state.slot_anchor_x_dip(0);
        state.set_hover_window_x(Some(p0_x));
        state.snap_fisheye_envelope(1.0);
        assert!((state.current_animated_bounds().width - rest_w).abs() < 1e-3);
        assert!((state.slots[0].scale.get() - 1.0).abs() < 1e-4);
        assert!(state.is_tooltip_visible());

        // Wallpaper luminance hysteresis (> 0.53 -> true, <= 0.45 -> false).
        assert!(!state.use_dark_running_dots);
        assert!(!state.update_running_dot_contrast_for_luma(0.53));
        assert!(state.update_running_dot_contrast_for_luma(0.54));
        assert!(state.update_running_dot_contrast_for_luma(0.49));
        assert!(state.update_running_dot_contrast_for_luma(0.46));
        assert!(!state.update_running_dot_contrast_for_luma(0.45));
        assert!(!state.update_running_dot_contrast_for_luma(0.50));
    }

    #[test]
    fn dock_p1_attention_bounce_five_hops_finish_after_hop_and_suppression() {
        let mut active_app = DockItemState::new("active", "Active");
        active_app.is_pinned = true;
        active_app.is_running = true;
        active_app.is_active = true;

        let mut bg_app = DockItemState::new("bg", "Mail");
        bg_app.is_pinned = true;
        bg_app.is_running = true;
        bg_app.is_active = false;

        let mut state = DockState::new(
            vec![active_app, bg_app],
            DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );

        // Suppressed for active foreground app.
        assert!(!state.start_attention_bounce(0));
        assert!(!state.has_active_bounce());

        // Starts cleanly for background app: 5 hops of (0.58s sine hop + 0.55s pause, 1.13s cycle).
        assert!(state.start_attention_bounce(1));
        assert!(state.has_active_bounce());
        // Anchor lazily at t = 10.0.
        assert!(state.step_animations_at(1.0 / 60.0, 10.0));
        // Hop 1 peak at t = 10.29 -> ~ -18.0 DIP.
        assert!(state.step_animations_at(1.0 / 60.0, 10.29));
        assert!((state.slots[1].icon_lift.get()[1] + 18.0).abs() < 0.2);
        // Pause between Hop 1 and Hop 2 at t = 10.80 -> exact 0.0 DIP.
        assert!(state.step_animations_at(1.0 / 60.0, 10.80));
        assert!(state.slots[1].icon_lift.get()[1].abs() < 1e-4);
        // Hop 5 peak at t = 14.81 (4 * 1.13 + 0.29 = 4.81) -> ~ -18.0 DIP.
        assert!(state.step_animations_at(1.0 / 60.0, 14.81));
        assert!((state.slots[1].icon_lift.get()[1] + 18.0).abs() < 0.2);
        // After 5th hop finishes at t = 15.15 (4 * 1.13 + 0.58 = 5.10) -> settles cleanly to 0 idle wakeups!
        assert!(!state.step_animations_at(1.0 / 60.0, 15.15));
        assert!(!state.has_active_bounce());
        assert!(!state.is_animating());
        assert!(state.slots[1].icon_lift.get()[1].abs() < 1e-4);

        // Focusing mid-hop finishes smoothly at end of current hop without mid-air snap.
        assert!(state.start_attention_bounce_for_app("bg"));
        assert!(state.step_animations_at(1.0 / 60.0, 20.0));
        assert!(state.step_animations_at(1.0 / 60.0, 20.20));
        state.finish_bounce_after_current_hop_for_app("bg");
        assert!(state.has_active_bounce(), "must finish current hop rather than snapping mid-air");
        assert!(state.step_animations_at(1.0 / 60.0, 20.45));
        assert!(state.slots[1].icon_lift.get()[1] < -1.0);
        assert!(!state.step_animations_at(1.0 / 60.0, 20.62));
        assert!(!state.has_active_bounce());

        // Reduce Motion suppresses attention bounce completely.
        state.set_reduce_motion(true);
        assert!(!state.start_attention_bounce(1));
        assert!(!state.has_active_bounce());
    }

    #[test]
    fn dock_p2_virtual_apps_launcher_slot_reorders_rejects_drops_and_hides_dot() {
        use std::sync::Mutex;

        let clicks = Arc::new(Mutex::new(Vec::<String>::new()));
        let clicks_cb = Arc::clone(&clicks);
        let sec_clicks = Arc::new(Mutex::new(Vec::<String>::new()));
        let sec_cb = Arc::clone(&sec_clicks);

        let mut finder = DockItemState::new("finder", "Finder");
        finder.is_pinned = true;
        finder.is_running = true;
        let mut apps = DockItemState::new_apps_launcher(UiLocale::ZhCn);
        // Even if someone flips `is_running = true`, virtual `rune:apps` never renders a running dot.
        apps.is_running = true;
        assert!(apps.is_virtual_apps_launcher());
        assert!(apps.is_pinned);

        let mut state = DockState::new(
            vec![apps, finder],
            DockCallbacks {
                on_click_app: Some(Arc::new(move |id| {
                    clicks_cb.lock().unwrap().push(id.to_string());
                })),
                on_secondary_click_app: Some(Arc::new(move |id, _x| {
                    sec_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );

        // Strictly rejects external file drops while regular pinned Finder accepts them.
        assert!(!state.accepts_file_drop_at_slot(0));
        assert!(state.accepts_file_drop_at_slot(1));
        state.set_drag_drop_hover_index(Some(0));
        assert_eq!(state.drag_drop_hover_index, None);

        // Participates in normal pinned drag-reorder.
        let rest = state.current_resting_bounds();
        let mid_y = rest.y + 30.0;
        let a_x = state.slot_anchor_x_dip(0);
        let f_x = state.slot_anchor_x_dip(1);
        assert!(state.on_pointer_down_drag(a_x, mid_y));
        assert!(state.on_pointer_move_drag(f_x + 12.0, mid_y));
        assert_eq!(
            state.on_pointer_up_drag(),
            DockDragOutcome::Reordered {
                app_id: DOCK_APPS_LAUNCHER_APP_ID.to_string(),
                from_index: 0,
                to_index: 1,
            }
        );
        let _ = state.take_suppressed_click();

        // Click + right-click fire callbacks without starting a closed-app launch bounce.
        state.items[1].is_running = false;
        let mut rt = rune::Runtime::new(
            state,
            crate::dock::dock_view,
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let (ax, ay) = rt.find("dock-btn-rune:apps").expect("apps btn");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.has_active_bounce(), "virtual rune:apps click must not launch-bounce");
        rt.secondary_down(ax, ay);
        rt.secondary_up(ax, ay);
        rt.frame(1.0 / 60.0);
        assert_eq!(*clicks.lock().unwrap(), vec![DOCK_APPS_LAUNCHER_APP_ID.to_string()]);
        assert_eq!(*sec_clicks.lock().unwrap(), vec![DOCK_APPS_LAUNCHER_APP_ID.to_string()]);
    }

    #[test]
    fn dock_poll_tracks_real_1x_elapsed_time_and_resets_when_settled() {
        let mut p0 = DockItemState::new("p0", "Finder");
        p0.is_pinned = true;
        p0.is_running = true;
        let mut p1 = DockItemState::new("p1", "Notes");
        p1.is_pinned = true;
        let state = DockState::new(
            vec![p0, p1],
            DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let mut rt = rune::Runtime::new(
            state,
            crate::dock::dock_view,
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(dock_poll);
        rt.frame(0.0);
        assert_eq!(rt.state.last_poll_now, None);

        // Hover triggers magnification spring; subsequent frames must integrate 1.0x elapsed dt.
        let (nx, ny) = rt.find("dock-btn-p1").expect("dock-btn-p1");
        rt.pointer_move(nx, ny);
        rt.frame(1.0 / 120.0);
        assert!(rt.state.last_poll_now.is_some());
        let pos_after_first = rt.state.envelope_spring.pos;
        rt.frame(1.0 / 120.0);
        assert!(
            rt.state.envelope_spring.pos > pos_after_first,
            "single 8.3ms step should advance spring smoothly (before={pos_after_first}, after={})",
            rt.state.envelope_spring.pos
        );

        // Leave Dock and step until both DockState springs and Live tooltip smoothers settle.
        rt.pointer_move(-10.0, -10.0);
        for step in 0..240 {
            let running = rt.frame(1.0 / 120.0);
            if step >= 2
                && !running
                && !rt.state.is_animating()
                && rt.state.last_poll_now.is_none()
            {
                break;
            }
        }
        assert_eq!(rt.state.last_poll_now, None);
        assert!(!rt.frame(1.0 / 120.0), "settled dock must emit 0 idle wakeups");
    }

    #[test]
    fn menubar_poll_resets_clock_when_idle() {
        let st = MenuBarState::default();
        let mut rt = rune::Runtime::new(
            st,
            crate::menubar::menubar_view,
            (1280.0, 28.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        assert_eq!(rt.state.last_tray_poll_now, None);

        rt.update(|s, tx| {
            assert!(s.update_wallpaper_top_contrast_for_luma(0.85));
            tx.wake_after(std::time::Duration::ZERO);
        });
        rt.frame(1.0 / 120.0);
        assert!(rt.state.last_tray_poll_now.is_some());
        for _ in 0..240 {
            rt.frame(1.0 / 120.0);
            if !rt.state.polarity_animating() && rt.state.last_tray_poll_now.is_none() {
                break;
            }
        }
        let _ = rt.frame(1.0 / 120.0);
        assert_eq!(rt.state.last_tray_poll_now, None);
        assert!(!rt.frame(1.0 / 120.0), "settled menubar must emit 0 idle wakeups");
    }

    #[test]
    fn menubar_inactive_monitor_dims_smoothly_to_055_and_snaps_under_reduce_motion() {
        let mut active = MenuBarState::default();
        assert!((active.effective_foreground_opacity() - 1.0).abs() < 1e-6);

        active.set_active_monitor(false);
        assert!(active.focus_alpha_animating());

        let mut rt = rune::Runtime::new(
            active,
            crate::menubar::menubar_view,
            (1440.0, crate::menubar::MENUBAR_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        for step in 1..=30 {
            rt.frame(step as f64 * (1.0 / 60.0));
        }
        assert!(!rt.state.focus_alpha_animating());
        assert!(
            (rt.state.effective_foreground_opacity() - 0.55).abs() < 1e-3,
            "inactive monitor MenuBar must settle to 0.55 foreground alpha"
        );

        let mut rm = MenuBarState {
            reduce_motion: true,
            ..Default::default()
        };
        rm.set_active_monitor(false);
        assert!(!rm.focus_alpha_animating());
        assert!((rm.effective_foreground_opacity() - 0.55).abs() < 1e-6);
    }

    #[test]
    fn win11_dock_suite4_critical_exit_zero_rebound_anchored_fisheye_and_hidden_flash_peek() {
        use crate::tokens::DOCK_PILL_HEIGHT_DIP;

        // 1. Exit offset covers pill + gap + POPOVER_SHADOW_MARGIN_DIP (36 DIP).
        const {
            assert!(
                DOCK_AUTO_HIDE_OFFSET_Y_DIP
                    >= DOCK_PILL_HEIGHT_DIP
                        + DOCK_BOTTOM_MARGIN_DIP
                        + POPOVER_SHADOW_MARGIN_DIP
                        - 1e-4
            );
        }
        assert!((dock_hide_opacity_for_progress(0.80) - 1.0).abs() < 1e-4);
        assert!(dock_hide_opacity_for_progress(0.90) < 0.99);
        assert!(dock_hide_opacity_for_progress(1.0).abs() < 1e-4);

        let mut s0 = DockItemState::new("app.0", "Finder");
        s0.is_pinned = true;
        s0.is_running = true;
        let mut s1 = DockItemState::new("app.1", "Notes");
        s1.is_pinned = true;
        s1.is_running = true;
        s1.is_active = false;
        let mut s2 = DockItemState::new("app.2", "Terminal");
        s2.is_pinned = true;

        let mut state = DockState::new(
            vec![s0, s1, s2],
            DockCallbacks::default(),
            (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let resting_y = state.current_resting_bounds().y;
        let hidden_y_expected = resting_y + DOCK_AUTO_HIDE_OFFSET_Y_DIP;

        // 2. Exit spring (zeta = 1.00) monotonically reaches off-screen with zero overshoot and 0 idle redraws.
        state.set_auto_hidden(true);
        let mut t = 1.0_f64;
        let dt = 1.0_f32 / 120.0;
        let mut prev_y = state.current_animated_bounds().y;
        for _ in 0..120 {
            let cont = state.step_animations_at(dt, t);
            let cur_y = state.current_animated_bounds().y;
            assert!(
                cur_y >= prev_y - 1e-4,
                "exit spring must be monotonic (no rebound): prev={prev_y}, cur={cur_y}"
            );
            assert!(
                cur_y <= hidden_y_expected + 1e-3,
                "exit spring must not overshoot hidden offset: cur={cur_y}, max={hidden_y_expected}"
            );
            prev_y = cur_y;
            t += f64::from(dt);
            if !cont {
                break;
            }
        }
        assert!((state.current_animated_bounds().y - hidden_y_expected).abs() < 0.05);
        assert!(state.pill_hide_opacity_value() < 1e-3);
        assert!(!state.is_animating(), "settled hidden Dock must stop GPU redraws (0 fps)");

        // 3. Enter spring (0.23s, zeta = 0.87) keeps overshoot < 1.2%, and mid-flight reversal preserves velocity.
        state.set_auto_hidden(false);
        let mut min_y = state.current_animated_bounds().y;
        for _ in 0..120 {
            let cont = state.step_animations_at(dt, t);
            min_y = min_y.min(state.current_animated_bounds().y);
            t += f64::from(dt);
            if !cont {
                break;
            }
        }
        let overshoot_ratio = (resting_y - min_y).max(0.0) / DOCK_AUTO_HIDE_OFFSET_Y_DIP;
        assert!(
            overshoot_ratio < 0.012,
            "enter overshoot ratio {overshoot_ratio:.4} exceeded 1.2%"
        );

        state.set_auto_hidden(true);
        for _ in 0..8 {
            let _ = state.step_animations_at(dt, t);
            t += f64::from(dt);
        }
        let vel_before = state.hide_spring_y.vel;
        let y_at_interrupt = state.current_animated_bounds().y;
        assert!(vel_before > 1.0);
        state.set_auto_hidden(false);
        assert!(
            (state.hide_spring_y.vel - vel_before).abs() < 1e-4,
            "mid-flight target flip must preserve instantaneous velocity"
        );
        let _ = state.step_animations_at(dt, t);
        // Immediate next frame continues smoothly from prior inertia without teleporting.
        assert!((state.current_animated_bounds().y - y_at_interrupt).abs() < 6.0);

        // 4. Zero-slip pointer-anchored fisheye keeps hovered icon center pinned under cursor.
        state.snap_auto_hidden(false);
        let center_x = state.slot_anchor_x_dip(1);
        state.set_hover_window_x(Some(center_x));
        state.snap_fisheye_envelope(1.0);
        assert!(
            state.slot_offset_x(1).abs() < 1e-3,
            "hovered icon shifted away from pointer by {} DIP",
            state.slot_offset_x(1)
        );
        assert!(state.slot_offset_x(0) < -2.0);
        assert!(state.slot_offset_x(2) > 2.0);
        state.set_hover_window_x(None);
        state.snap_fisheye_envelope(0.0);

        // 5. Hidden-Dock 580 ms HSHELL_FLASH peek lifts ONLY the flashing icon above bottom edge
        //    while keeping the Dock pill and running dots off-screen (`pill_hide_opacity == 0`).
        state.snap_auto_hidden(true);
        assert!(state.pill_hide_opacity_value().abs() < 1e-4);
        assert!(state.start_attention_bounce(1));
        assert!(state.has_active_hidden_attention_peek());
        assert!(state.step_animations_at(dt, 10.0));
        assert!(state.step_animations_at(dt, 10.29));
        assert!(
            state.pill_hide_opacity_value().abs() < 1e-4,
            "Dock pill must remain hidden during background flash bounce"
        );
        assert!(
            (state.current_animated_bounds().y - hidden_y_expected).abs() < 1e-3,
            "Dock pill bounds must stay off-screen during flash bounce"
        );
        assert!(
            state.slot_icon_lift_y(1) < -80.0 && (state.slot_icon_opacity(1) - 1.0).abs() < 1e-4,
            "flashing icon must hop above bottom edge with full opacity (lift={}, alpha={})",
            state.slot_icon_lift_y(1),
            state.slot_icon_opacity(1)
        );
        assert!(
            state.slot_icon_opacity(0) < 1e-3,
            "non-flashing icons must remain hidden off-screen"
        );
        // After hop finishes at 0.58s, settles cleanly.
        assert!(state.step_animations_at(dt, 10.60));
        assert!(!state.has_active_bounce() || state.slot_icon_lift_y(1).abs() < 1e-4);
    }
}
