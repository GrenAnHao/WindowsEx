use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use rune::{Live, Pixels, TextEdit, Tx};

use crate::appearance::GlassEffectStyle;
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, PANEL_POP_INITIAL_SCALE, SPRING_STACK_EDITOR_CAROUSEL, set_live_with_motion,
};
use crate::motion_config::MotionConfig;

use super::super::battery::BatteryPopoverState;
use super::super::layout::compute_popover_size_dip;
use super::super::notification::{NotificationCenterState, group_notification_items};
use super::super::window_fan::{WindowFanHoverCallback, WindowFanSelectCallback};
use super::content::{
    PopoverCallbacks, PopoverContent, PopoverMenuActionCallback, popover_corner_radius_dip,
};
use super::control_center::{
    CcRowGestureState, ControlCenterSheetKind, ControlCenterSliderKind, ControlCenterState,
};
use super::menu_items::{MenuConfirmFlash, MenuSubmenuSide, PopoverSubmenuChangedCallback};

/// Complete state owned by the shared `PopoverWindow` Rune surface.
pub struct PopoverState {
    pub content: PopoverContent,
    pub is_open: bool,
    pub dark: bool,
    pub locale: UiLocale,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub glass_effect_style: GlassEffectStyle,
    pub glass_refraction_strength: u32,
    pub option_alt_held: bool,
    pub motion_config: MotionConfig,
    pub hovered_menu_index: Option<usize>,
    pub open_submenu_index: Option<usize>,
    pub hovered_submenu_item_index: Option<usize>,
    pub submenu_side: MenuSubmenuSide,
    pub shadow_margin_dip: f32,
    pub active_slider_drag: bool,
    pub volume_slider_card_rect_dip: Option<(f32, f32, f32, f32)>,
    pub callbacks: PopoverCallbacks,
    /// Currently open iOS-style morphing floating sheet inside Control Center (`None` = Bento grid).
    pub active_floating_sheet: Option<ControlCenterSheetKind>,
    pub(crate) sheet_render_kind: Option<ControlCenterSheetKind>,
    pub(crate) sheet_origin_rect_dip: [f32; 4],
    pub(crate) sheet_anim: AnalyticSpring1D,
    pub(crate) sheet_last_step_now: f64,
    pub(crate) sheet_push_up_dy: f32,
    pub(crate) cc_row_rects_dip: HashMap<ControlCenterSheetKind, [f32; 4]>,
    pub(crate) cc_hovered_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_hovered_outer: Option<ControlCenterSheetKind>,
    pub(crate) cc_pressed_circle: Option<ControlCenterSheetKind>,
    pub(crate) cc_row_gesture: Option<CcRowGestureState>,
    pub(crate) cc_pull_preview: Option<(ControlCenterSheetKind, f32)>,
    pub(crate) cc_copied_ip_flash: Option<(String, f64)>,
    pub(crate) wifi_password_target_ssid: Option<String>,
    pub(crate) wifi_password_target_security: String,
    pub(crate) wifi_password_target_cipher: String,
    pub(crate) wifi_password_target_guid: u128,
    pub(crate) wifi_password_edit: TextEdit,
    pub(crate) widget_settings_edit: TextEdit,
    pub(crate) widget_settings_edit_alt: TextEdit,
    pub(crate) gallery_search_edit: TextEdit,
    #[allow(dead_code)]
    pub(crate) gallery_scroll_bits: Arc<(AtomicU32, AtomicU32)>,
    pub(crate) stack_editor_scroll: AnalyticSpring1D,
    pub(crate) stack_wheel_cooldown_until: f64,
    pub(crate) drag_out_dimmed: bool,
    pub(crate) photo_cache: HashMap<String, Pixels>,
    pub(crate) photo_cache_order: std::collections::VecDeque<String>,
    pub(crate) wifi_password_revealed: bool,
    pub(crate) wifi_password_error: Option<String>,
    pub(crate) active_slider_target: Option<ControlCenterSliderKind>,
    pub(crate) open_generation: u64,
    pub(crate) hover_switch_instant: bool,
    pub(crate) confirm_flash: Option<MenuConfirmFlash>,
    pub(crate) clock_now: f64,
    pub(crate) enter_scale: Live<f32>,
    pub(crate) enter_opacity: Live<f32>,
    pub(crate) content_opacity: Live<f32>,
    pub(crate) content_opacity_scalar: f32,
    pub(crate) open_reveal_started_at: Option<f64>,
    pub(crate) open_reveal_pending: bool,
    pub(crate) on_downloads_stack_action: Option<PopoverMenuActionCallback>,
    pub(crate) on_window_fan_select: Option<WindowFanSelectCallback>,
    pub(crate) on_window_fan_hover: Option<WindowFanHoverCallback>,
    pub(crate) on_submenu_changed: Option<PopoverSubmenuChangedCallback>,
    pub(crate) window_fan_thumbs: HashMap<isize, Pixels>,
    pub(crate) window_fan_icons: HashMap<isize, Pixels>,
    pub(crate) window_fan_open: AnalyticSpring1D,
    pub(crate) window_fan_lifts: Vec<AnalyticSpring1D>,
    pub(crate) window_fan_hovered: Option<usize>,
    pub(crate) window_fan_top: Option<usize>,
    pub(crate) window_fan_last_step_now: f64,
    pub(crate) notification_icons: HashMap<String, Pixels>,
    pub(crate) cc_media_artwork: Option<Pixels>,
    pub(crate) cc_media_artwork_hash: u64,
}

impl Default for PopoverState {
    fn default() -> Self {
        Self::new(PopoverContent::default(), PopoverCallbacks::default())
    }
}

impl PopoverState {
    /// Creates a new `PopoverState` initially closed (settled at rest).
    pub fn new(content: PopoverContent, callbacks: PopoverCallbacks) -> Self {
        let locale = match &content {
            PopoverContent::ControlCenter(cc) => cc.locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale,
            PopoverContent::NotificationCenter(nc) => nc.locale,
            PopoverContent::Battery(bat) => bat.locale,
            PopoverContent::AboutPc(about) => about.locale,
            PopoverContent::WidgetGallery(gal) => gal.locale,
            PopoverContent::StackEditor(ed) => ed.locale,
            PopoverContent::WidgetInspector(insp) => insp.locale,
            PopoverContent::WidgetSettings(ws) => ws.locale,
            PopoverContent::VolumeHud { locale, .. }
            | PopoverContent::DownloadsStack { locale, .. }
            | PopoverContent::WindowFan { locale, .. } => *locale,
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => UiLocale::default(),
        };
        let mut pw_edit = TextEdit::default();
        pw_edit.set_single_line(true);
        pw_edit.set_secure(true);
        let mut settings_edit = TextEdit::default();
        settings_edit.set_single_line(true);
        let mut settings_edit_alt = TextEdit::default();
        settings_edit_alt.set_single_line(true);
        let mut gallery_edit = TextEdit::default();
        gallery_edit.set_single_line(true);
        let stack_init = match &content {
            PopoverContent::StackEditor(ed) => ed.active_index as f32,
            _ => 0.0,
        };
        let mut st = Self {
            content,
            is_open: false,
            dark: true,
            locale,
            reduce_motion: false,
            reduce_transparency: false,
            glass_effect_style: GlassEffectStyle::LiquidGlass,
            glass_refraction_strength: 100,
            option_alt_held: false,
            motion_config: MotionConfig::default(),
            hovered_menu_index: None,
            open_submenu_index: None,
            hovered_submenu_item_index: None,
            submenu_side: MenuSubmenuSide::Right,
            shadow_margin_dip: 0.0,
            active_slider_drag: false,
            volume_slider_card_rect_dip: None,
            callbacks,
            active_floating_sheet: None,
            sheet_render_kind: None,
            sheet_origin_rect_dip: [14.0, 14.0, 138.0, 54.0],
            sheet_anim: AnalyticSpring1D::with_tolerance(0.0, 0.005, 0.05),
            sheet_last_step_now: 0.0,
            sheet_push_up_dy: 0.0,
            cc_row_rects_dip: HashMap::new(),
            cc_hovered_circle: None,
            cc_hovered_outer: None,
            cc_pressed_circle: None,
            cc_row_gesture: None,
            cc_pull_preview: None,
            cc_copied_ip_flash: None,
            wifi_password_target_ssid: None,
            wifi_password_target_security: String::new(),
            wifi_password_target_cipher: String::new(),
            wifi_password_target_guid: 0,
            wifi_password_edit: pw_edit,
            widget_settings_edit: settings_edit,
            widget_settings_edit_alt: settings_edit_alt,
            gallery_search_edit: gallery_edit,
            gallery_scroll_bits: Arc::new((
                AtomicU32::new(0.0_f32.to_bits()),
                AtomicU32::new(420.0_f32.to_bits()),
            )),
            stack_editor_scroll: AnalyticSpring1D::with_tolerance(stack_init, 0.005, 0.02),
            stack_wheel_cooldown_until: 0.0,
            drag_out_dimmed: false,
            photo_cache: HashMap::new(),
            photo_cache_order: std::collections::VecDeque::new(),
            wifi_password_revealed: false,
            wifi_password_error: None,
            active_slider_target: None,
            open_generation: 0,
            hover_switch_instant: false,
            confirm_flash: None,
            clock_now: 0.0,
            enter_scale: Live::new(1.0),
            enter_opacity: Live::new(1.0),
            content_opacity: Live::new(1.0),
            content_opacity_scalar: 1.0,
            open_reveal_started_at: None,
            open_reveal_pending: false,
            on_downloads_stack_action: None,
            on_window_fan_select: None,
            on_window_fan_hover: None,
            on_submenu_changed: None,
            window_fan_thumbs: HashMap::new(),
            window_fan_icons: HashMap::new(),
            window_fan_open: AnalyticSpring1D::normalized(1.0),
            window_fan_lifts: Vec::new(),
            window_fan_hovered: None,
            window_fan_top: None,
            window_fan_last_step_now: 0.0,
            notification_icons: HashMap::new(),
            cc_media_artwork: None,
            cc_media_artwork_hash: 0,
        };
        st.sync_window_fan_textures();
        st.sync_window_fan_motion_slots(false);
        st.sync_notification_icons();
        st.sync_cc_media_artwork();
        st
    }

    /// Registers an optional dedicated callback invoked when a file/folder or "Open in Explorer"
    /// inside [`PopoverContent::DownloadsStack`] is clicked (falls back to
    /// `callbacks.on_menu_action` when unset, preserving full [`PopoverCallbacks`] struct-literal
    /// compatibility).
    pub fn set_on_downloads_stack_action(&mut self, cb: Option<PopoverMenuActionCallback>) {
        self.on_downloads_stack_action = cb;
    }

    /// Registers an optional callback notified whenever a cascading menu submenu opens or closes.
    pub fn set_on_submenu_changed(&mut self, cb: Option<PopoverSubmenuChangedCallback>) {
        self.on_submenu_changed = cb;
    }

    pub(crate) fn emit_downloads_stack_action(&self, action_id: &str) {
        if let Some(cb) = &self.on_downloads_stack_action {
            cb(action_id);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            cb(action_id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    pub(crate) fn step_stack_editor_spring(&mut self, dt: f32) -> (bool, bool) {
        if !matches!(self.content, PopoverContent::StackEditor(_))
            || self.stack_editor_scroll.settled
        {
            return (false, false);
        }
        let changed = self.stack_editor_scroll.step_with_motion(
            SPRING_STACK_EDITOR_CAROUSEL,
            dt,
            self.reduce_motion,
        );
        (changed, !self.stack_editor_scroll.settled)
    }

    /// Updates `reduce_motion` and snaps any spatial scale to `1.0` if active.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
        if reduce_motion {
            self.enter_scale.snap(1.0);
            self.snap_content_opacity(1.0);
            self.window_fan_open.snap_to(1.0);
            for (i, spring) in self.window_fan_lifts.iter_mut().enumerate() {
                spring.snap_to(if self.window_fan_hovered == Some(i) { 1.0 } else { 0.0 });
            }
        }
    }

    /// Updates `reduce_transparency` (Windows Transparency Effects Off / High Contrast).
    pub fn set_reduce_transparency(&mut self, reduce_transparency: bool) {
        self.reduce_transparency = reduce_transparency;
    }

    /// Updates the active [`GlassEffectStyle`] for this popover surface.
    pub fn set_glass_effect_style(&mut self, style: GlassEffectStyle) {
        self.glass_effect_style = style;
    }

    /// Updates Liquid Glass edge refraction intensity (`0..=150%`) for this popover surface.
    pub fn set_glass_refraction_strength(&mut self, strength: u32) {
        self.glass_refraction_strength = strength.min(150);
    }

    /// Updates live `Option/Alt` modifier state for alternate menu labels & destructive styling.
    pub fn set_option_alt_held(&mut self, held: bool) {
        self.option_alt_held = held;
    }

    /// Updates the 3-tier [`MotionConfig`] controlling confirmation flash pulses & fade timing.
    pub fn set_motion_config(&mut self, cfg: MotionConfig) {
        self.motion_config = cfg;
    }

    /// Opens the popover with `content` and arms the calibrated entrance transition
    /// (`SPRING_PANEL_POP` `0.96 -> 1.0` for Control Center / About PC, `TRANSITION_MENU_OPEN`
    /// `0.08s` for dropdown menus, or pure opacity fade without spatial scale when `reduce_motion` is true).
    pub fn open(&mut self, content: PopoverContent) {
        self.clear_window_fan_hover_notify();
        self.flush_confirm_flash_action_for_transition();
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::Battery(bat) => self.locale = bat.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::WidgetGallery(gal) => {
                self.locale = gal.locale;
                self.gallery_search_edit = TextEdit::new(&gal.search_query);
                self.gallery_search_edit.set_single_line(true);
            }
            PopoverContent::StackEditor(ed) => {
                self.locale = ed.locale;
                self.stack_editor_scroll.snap_to(ed.active_index as f32);
            }
            PopoverContent::WidgetInspector(insp) => self.locale = insp.locale,
            PopoverContent::WidgetSettings(ws) => {
                self.locale = ws.locale;
                self.widget_settings_edit = TextEdit::new(
                    ws.settings.get("caption").map(String::as_str).unwrap_or(""),
                );
                self.widget_settings_edit.set_single_line(true);
                self.widget_settings_edit_alt = TextEdit::new(
                    ws.settings.get("photo_dir").map(String::as_str).unwrap_or(""),
                );
                self.widget_settings_edit_alt.set_single_line(true);
            }
            PopoverContent::VolumeHud { locale, .. }
            | PopoverContent::DownloadsStack { locale, .. }
            | PopoverContent::WindowFan { locale, .. } => self.locale = *locale,
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.drag_out_dimmed = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(false);
        self.content = content;
        self.sync_photo_cache_for_content();
        self.sync_window_fan_textures();
        self.sync_window_fan_motion_slots(true);
        self.sync_notification_icons();
        self.sync_cc_media_artwork();
        self.is_open = true;
        self.open_generation = self.open_generation.wrapping_add(1);
        let init_scale = if self.reduce_motion {
            1.0
        } else {
            match self.content {
                PopoverContent::ControlCenter(_)
                | PopoverContent::NetworkMenu(_)
                | PopoverContent::NotificationCenter(_)
                | PopoverContent::Battery(_)
                | PopoverContent::AboutPc(_)
                | PopoverContent::WidgetGallery(_)
                | PopoverContent::StackEditor(_)
                | PopoverContent::WidgetInspector(_)
                | PopoverContent::WidgetSettings(_) => PANEL_POP_INITIAL_SCALE,
                PopoverContent::Menu { .. }
                | PopoverContent::Tooltip(_)
                | PopoverContent::VolumeHud { .. }
                | PopoverContent::DownloadsStack { .. }
                | PopoverContent::WindowFan { .. } => 1.0,
            }
        };
        self.enter_scale.snap(init_scale);
        self.enter_opacity.snap(0.0);
        self.snap_content_opacity(if self.reduce_motion { 1.0 } else { 0.0 });
        self.open_reveal_started_at = None;
        self.open_reveal_pending = !self.reduce_motion;
    }

    /// Seamlessly replaces the popover's content in-place while already open (e.g. macOS MenuBar
    /// Hover-to-Switch or moving between tray tooltips) with `0.00s` instant cut.
    pub fn switch_content(&mut self, content: PopoverContent) {
        self.clear_window_fan_hover_notify();
        self.flush_confirm_flash_action_for_transition();
        match &content {
            PopoverContent::ControlCenter(cc) => self.locale = cc.locale,
            PopoverContent::NetworkMenu(net) => self.locale = net.cc.locale,
            PopoverContent::NotificationCenter(nc) => self.locale = nc.locale,
            PopoverContent::Battery(bat) => self.locale = bat.locale,
            PopoverContent::AboutPc(about) => self.locale = about.locale,
            PopoverContent::WidgetGallery(gal) => {
                self.locale = gal.locale;
                self.gallery_search_edit = TextEdit::new(&gal.search_query);
                self.gallery_search_edit.set_single_line(true);
            }
            PopoverContent::StackEditor(ed) => {
                self.locale = ed.locale;
                self.stack_editor_scroll.snap_to(ed.active_index as f32);
            }
            PopoverContent::WidgetInspector(insp) => self.locale = insp.locale,
            PopoverContent::WidgetSettings(ws) => {
                self.locale = ws.locale;
                self.widget_settings_edit = TextEdit::new(
                    ws.settings.get("caption").map(String::as_str).unwrap_or(""),
                );
                self.widget_settings_edit.set_single_line(true);
                self.widget_settings_edit_alt = TextEdit::new(
                    ws.settings.get("photo_dir").map(String::as_str).unwrap_or(""),
                );
                self.widget_settings_edit_alt.set_single_line(true);
            }
            PopoverContent::VolumeHud { locale, .. }
            | PopoverContent::DownloadsStack { locale, .. }
            | PopoverContent::WindowFan { locale, .. } => self.locale = *locale,
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
        self.drag_out_dimmed = false;
        self.hover_switch_instant = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        if !matches!(content, PopoverContent::ControlCenter(_)) {
            self.volume_slider_card_rect_dip = None;
            self.reset_cc_sheet_state(true);
        }
        self.content = content;
        self.sync_photo_cache_for_content();
        self.sync_window_fan_textures();
        self.sync_window_fan_motion_slots(true);
        self.sync_notification_icons();
        self.sync_cc_media_artwork();
        self.is_open = true;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.snap_content_opacity(1.0);
        self.open_reveal_started_at = None;
        self.open_reveal_pending = false;
        self.window_fan_open.snap_to(1.0);
        self.window_fan_last_step_now = 0.0;
    }

    /// Closes the popover and resets entrance/flash state.
    pub fn close(&mut self) {
        self.clear_window_fan_hover_notify();
        self.flush_confirm_flash_action();
        self.clear_photo_cache();
        self.cc_media_artwork = None;
        self.cc_media_artwork_hash = 0;
        self.is_open = false;
        self.open_reveal_started_at = None;
        self.open_reveal_pending = false;
        self.drag_out_dimmed = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        let target_scale = if self.reduce_motion {
            1.0
        } else {
            PANEL_POP_INITIAL_SCALE
        };
        set_live_with_motion(&self.enter_scale, target_scale, self.reduce_motion);
        self.enter_opacity.set(0.0);
        if self.reduce_motion {
            self.snap_content_opacity(1.0);
        } else {
            self.set_content_opacity(0.0);
        }
    }

    /// Hard-hides the popover in `0 ms` on the current frame (`is_open = false`,
    /// `enter_opacity = 0.0`, `content_opacity = 0.0`, `enter_scale = 1.0`) without triggering
    /// any `80/90 ms` close fade-out animation.
    pub fn hard_hide(&mut self) {
        self.clear_window_fan_hover_notify();
        self.flush_confirm_flash_action();
        self.clear_photo_cache();
        self.cc_media_artwork = None;
        self.cc_media_artwork_hash = 0;
        self.is_open = false;
        self.drag_out_dimmed = false;
        self.hover_switch_instant = false;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.volume_slider_card_rect_dip = None;
        self.reset_cc_sheet_state(true);
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(0.0);
        self.snap_content_opacity(0.0);
        self.open_reveal_started_at = None;
        self.open_reveal_pending = false;
    }

    /// Read-only accessor returning the current `enter_opacity` scalar (`0.0..=1.0`).
    #[inline]
    pub fn enter_opacity_value(&self) -> f32 {
        self.enter_opacity.get()
    }

    /// Returns `true` when the popover is currently open displaying a [`PopoverContent::Tooltip`].
    #[inline]
    pub fn is_tooltip_visible(&self) -> bool {
        self.is_open && matches!(self.content, PopoverContent::Tooltip(_))
    }

    /// Snaps the entrance spring directly to its settled pose (`scale = 1.0`, `opacity = 1.0`).
    pub fn snap_open_settled(&mut self) {
        self.is_open = true;
        self.confirm_flash = None;
        self.hovered_menu_index = None;
        self.open_submenu_index = None;
        self.hovered_submenu_item_index = None;
        self.active_slider_drag = false;
        self.active_slider_target = None;
        self.enter_scale.snap(1.0);
        self.enter_opacity.snap(1.0);
        self.snap_content_opacity(1.0);
        self.open_reveal_started_at = None;
        self.open_reveal_pending = false;
        self.window_fan_open.snap_to(1.0);
        self.window_fan_last_step_now = 0.0;
    }

    /// Updates Control Center metrics/media in-place when Control Center is already open without
    /// re-triggering the entrance spring.
    pub fn update_control_center(&mut self, next: ControlCenterState) {
        if matches!(self.content, PopoverContent::ControlCenter(_)) {
            self.locale = next.locale;
            self.content = PopoverContent::ControlCenter(next);
            self.sync_cc_media_artwork();
        }
    }

    /// Updates the standalone MenuBar Network Switcher state in-place while preserving the
    /// user's selected `[ Wireless | Wired ]` tab and any active inline password drawer.
    pub fn update_network_menu(&mut self, next_cc: ControlCenterState) {
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            self.locale = next_cc.locale;
            net.cc = next_cc;
        }
    }

    /// Updates Notification Center items/DND state in-place when Notification Center is already
    /// open without re-triggering the entrance spring (preserving expanded group state across
    /// refreshes for groups that still contain notifications).
    pub fn update_notification_center(&mut self, mut next: NotificationCenterState) {
        if let PopoverContent::NotificationCenter(ref current) = self.content {
            if next.expanded_groups.is_empty() && !current.expanded_groups.is_empty() {
                let live_groups: std::collections::HashSet<String> =
                    group_notification_items(&next.items)
                        .into_iter()
                        .map(|g| g.group_key)
                        .collect();
                next.expanded_groups = current
                    .expanded_groups
                    .iter()
                    .filter(|k| live_groups.contains(*k))
                    .cloned()
                    .collect();
            }
            self.locale = next.locale;
            self.content = PopoverContent::NotificationCenter(next);
            self.sync_notification_icons();
        }
    }

    /// Updates the open [`PopoverContent::Battery`] payload in-place without re-triggering
    /// the entrance animation.
    pub fn update_battery_popover(&mut self, next: BatteryPopoverState) {
        if matches!(self.content, PopoverContent::Battery(_)) {
            self.locale = next.locale;
            self.content = PopoverContent::Battery(next);
        }
    }

    /// Updates `self.locale` and synchronizes any open Control Center, Network Menu,
    /// Notification Center, About PC, or Volume HUD payload in-place.
    pub fn set_locale(&mut self, locale: UiLocale) {
        self.locale = locale;
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => cc.locale = locale,
            PopoverContent::NetworkMenu(net) => net.cc.locale = locale,
            PopoverContent::NotificationCenter(nc) => nc.locale = locale,
            PopoverContent::Battery(bat) => bat.locale = locale,
            PopoverContent::AboutPc(about) => about.locale = locale,
            PopoverContent::WidgetGallery(gal) => gal.locale = locale,
            PopoverContent::StackEditor(ed) => ed.locale = locale,
            PopoverContent::WidgetInspector(insp) => insp.locale = locale,
            PopoverContent::WidgetSettings(ws) => ws.locale = locale,
            PopoverContent::VolumeHud { locale: loc, .. }
            | PopoverContent::DownloadsStack { locale: loc, .. }
            | PopoverContent::WindowFan { locale: loc, .. } => *loc = locale,
            PopoverContent::Menu { .. } | PopoverContent::Tooltip(_) => {}
        }
    }

    /// Sets the transparent outer shadow margin (in DIPs) wrapped around the popover card.
    pub fn set_shadow_margin_dip(&mut self, margin_dip: f32) {
        self.shadow_margin_dip = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
    }

    /// Returns the logical `(width_dip, height_dip)` of the popover glass card itself.
    pub fn card_size_dip(&self) -> (f32, f32) {
        if let Some(layout) = self.active_menu_layout_dip() {
            return layout.total_size;
        }
        compute_popover_size_dip(&self.content)
    }

    /// Returns the exact logical `(width_dip, height_dip)` needed to host the current content.
    pub fn size_dip(&self) -> (f32, f32) {
        self.card_size_dip()
    }

    /// Returns the full host-window logical `(width_dip, height_dip)` including
    /// symmetric [`Self::shadow_margin_dip`] padding on every side.
    pub fn window_size_dip(&self) -> (f32, f32) {
        let (cw, ch) = self.card_size_dip();
        let m = self.shadow_margin_dip.max(0.0);
        (cw + 2.0 * m, ch + 2.0 * m)
    }

    /// Returns `true` when `(window_x_dip, window_y_dip)` in Popover-window DIPs falls inside
    /// the inner card bounds (or open cascading submenu/bridge rects, excluding transparent margins).
    pub fn is_point_in_card_dip(&self, window_x_dip: f32, window_y_dip: f32) -> bool {
        if !window_x_dip.is_finite() || !window_y_dip.is_finite() {
            return false;
        }
        let m = self.shadow_margin_dip.max(0.0);
        let lx = window_x_dip - m;
        let ly = window_y_dip - m;
        if let Some(layout) = self.active_menu_layout_dip()
            && let Some(sr) = layout.submenu_rect
        {
            let in_r = |r: [f32; 4]| {
                lx >= r[0] && lx <= r[0] + r[2] && ly >= r[1] && ly <= r[1] + r[3]
            };
            return in_r(layout.parent_rect)
                || in_r(sr)
                || layout.bridge_rect.is_some_and(in_r);
        }
        let (cw, ch) = self.card_size_dip();
        lx >= 0.0 && lx <= cw && ly >= 0.0 && ly <= ch
    }

    /// Returns the corner radius (in DIPs) for the current content.
    pub fn corner_radius_dip(&self) -> f32 {
        popover_corner_radius_dip(&self.content)
    }

    /// Handles `Escape` with strict layered priority:
    /// 1. Open cascading menu submenu -> collapse submenu first (`true`).
    /// 2. Control Center / NetworkMenu inline Wi-Fi password drawer -> close drawer (`true`).
    /// 3. Control Center iOS floating sheet -> collapse back to Bento grid (`true`).
    /// 4. Otherwise returns `false` so caller dismisses the entire popover.
    pub fn handle_escape_key(&mut self, tx: Option<&mut Tx>) -> bool {
        if matches!(self.content, PopoverContent::Menu { .. })
            && self.open_submenu_index.is_some()
        {
            self.close_submenu();
            if let Some(t) = tx {
                t.instant();
            }
            return true;
        }
        if matches!(
            self.content,
            PopoverContent::ControlCenter(_) | PopoverContent::NetworkMenu(_)
        ) && self.wifi_password_target_ssid.is_some()
        {
            self.close_wifi_password(true);
            return true;
        }
        if matches!(self.content, PopoverContent::ControlCenter(_))
            && self.active_floating_sheet.is_some()
        {
            self.close_cc_floating_sheet(tx);
            return true;
        }
        false
    }

    /// Updates cross-window drag dimming on the popover card; returns `true` when changed.
    pub fn set_drag_out_dimmed(&mut self, dimmed: bool) -> bool {
        let changed = self.drag_out_dimmed != dimmed;
        self.drag_out_dimmed = dimmed;
        changed
    }

    /// Snaps the visual Stack Editor carousel spring directly to `index`.
    pub fn snap_stack_editor_scroll(&mut self, index: f32) {
        self.stack_editor_scroll.snap_to(index);
    }

    /// Animates the visual Stack Editor carousel spring toward `index`.
    pub fn retarget_stack_editor_scroll(&mut self, index: f32) {
        self.stack_editor_scroll.retarget(index);
    }
}
