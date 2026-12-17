use std::collections::{HashMap, HashSet};

use rune::Live;

use crate::appearance::GlassEffectStyle;
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, MENUBAR_INACTIVE_FOREGROUND_ALPHA, set_live2_with_motion,
    set_live_with_motion,
};
use crate::motion_config::MotionConfig;
use crate::tokens::{
    MENUBAR_TRAY_DEFAULT_SPACING_DIP, MENUBAR_TRAY_MAX_SPACING_DIP, MENUBAR_TRAY_MIN_SPACING_DIP,
};
use crate::tray_strip::{TrayDragPhase, TrayTooltipFsm};

use super::super::common::next_light_wallpaper_top_for_luma;
use super::super::tray::{MenuBarTriggerKind, TrayIconViewItem, VolumeHudState};
use super::callbacks_and_types::{
    MenuBarBackdropMode, MenuBarCallbacks, MenuBarNetworkIconState, MenuBarTriggerAnchors,
};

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
    /// Selected backdrop frosted glass preset (`LiquidGlass` default).
    pub glass_effect_style: GlassEffectStyle,
    /// User-configurable Liquid Glass edge refraction strength percentage (`0..=150`).
    pub glass_refraction_strength: u32,
    /// Horizontal spacing between adjacent System Tray icons in DIPs (`1..=14`, default `6.0`).
    pub tray_item_gap_dip: f32,
    /// Whether hovering or pressing a System Tray icon shows a rounded hover focus highlight (`true` default).
    pub tray_hover_bg: bool,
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
    /// Opt-in Rune `.on_press` trigger dispatch for `--desktop` headless recordings where Win32
    /// `MenuBarCompositor` subclasses are absent (`false` in live mode & default unit states).
    pub headless_direct_triggers: bool,
    pub callbacks: MenuBarCallbacks,
    pub anchors: MenuBarTriggerAnchors,
    /// Layout-measured local DIP rect (`[x, y, width, height]`) of the Clock button.
    pub clock_rect_dip: [f32; 4],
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
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_refraction_strength: 100,
            tray_item_gap_dip: MENUBAR_TRAY_DEFAULT_SPACING_DIP,
            tray_hover_bg: true,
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
            headless_direct_triggers: false,
            callbacks: MenuBarCallbacks::default(),
            anchors: MenuBarTriggerAnchors::default(),
            clock_rect_dip: [0.0; 4],
        }
    }
}

impl MenuBarState {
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

    /// Updates [`GlassEffectStyle`] for the MenuBar.
    #[inline]
    pub fn set_glass_effect_style(&mut self, style: GlassEffectStyle) {
        self.glass_effect_style = style;
    }

    /// Updates Liquid Glass edge refraction strength (`0..=150%`).
    #[inline]
    pub fn set_glass_refraction_strength(&mut self, strength: u32) {
        self.glass_refraction_strength = strength.min(150);
    }

    /// Returns the clamped effective System Tray horizontal icon gap in DIPs (`1.0..=14.0`).
    #[inline]
    pub fn effective_tray_item_gap_dip(&self) -> f32 {
        if self.tray_item_gap_dip.is_finite() {
            self.tray_item_gap_dip
                .clamp(MENUBAR_TRAY_MIN_SPACING_DIP, MENUBAR_TRAY_MAX_SPACING_DIP)
        } else {
            MENUBAR_TRAY_DEFAULT_SPACING_DIP
        }
    }

    /// Updates horizontal System Tray icon spacing in DIPs (`1.0..=14.0`).
    #[inline]
    pub fn set_tray_item_gap_dip(&mut self, gap_dip: f32) {
        let clamped = if gap_dip.is_finite() {
            gap_dip.clamp(MENUBAR_TRAY_MIN_SPACING_DIP, MENUBAR_TRAY_MAX_SPACING_DIP)
        } else {
            MENUBAR_TRAY_DEFAULT_SPACING_DIP
        };
        if (self.tray_item_gap_dip - clamped).abs() > 1e-3 {
            self.tray_item_gap_dip = clamped;
            self.tray_rects.clear();
            self.tray_anchors.clear();
        }
    }

    /// Enables or disables the rounded hover/press background pill behind System Tray icons.
    #[inline]
    pub fn set_tray_hover_bg(&mut self, enabled: bool) {
        self.tray_hover_bg = enabled;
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
