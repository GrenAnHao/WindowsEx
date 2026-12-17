use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use rune::{Live, Pixels, TextEdit, Tx};

use crate::appearance::GlassEffectStyle;
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, PANEL_POP_INITIAL_SCALE, SPRING_STACK_EDITOR_CAROUSEL,
    SPRING_WINDOW_FAN_LIFT, SPRING_WINDOW_FAN_OPEN, set_live_with_motion,
};
use crate::motion_config::MotionConfig;
use crate::state::load_straight_rgba;
use crate::tokens::{WINDOW_FAN_ARC_DEFAULT_ASPECT, WINDOW_FAN_MAX_CARDS};

use super::super::battery::BatteryPopoverState;
use super::super::hit_test::hit_test_window_fan_card_with_motion;
use super::super::layout::compute_popover_size_dip;
use super::super::notification::{NotificationCenterState, group_notification_items};
use super::super::window_fan::{
    WINDOW_FAN_SELECT_PREFIX, WindowFanCard, WindowFanCardHit, WindowFanSelectCallback,
};
use super::super::window_fan_layout::{compute_window_fan_arc_layout, hover_card_at};
use super::content::{
    PopoverCallbacks, PopoverContent, PopoverMenuActionCallback, RgbaImage,
    popover_corner_radius_dip,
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

    /// Registers an optional dedicated callback invoked with `(hwnd, is_minimized)` when a card
    /// inside [`PopoverContent::WindowFan`] is clicked (falls back to `callbacks.on_menu_action`
    /// with `"window_fan:select:<hwnd>:<0|1>"` when unset).
    pub fn set_on_window_fan_select(&mut self, cb: Option<WindowFanSelectCallback>) {
        self.on_window_fan_select = cb;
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

    pub(crate) fn emit_window_fan_select(&self, hwnd: isize, is_minimized: bool) {
        if let Some(cb) = &self.on_window_fan_select {
            cb(hwnd, is_minimized);
        } else if let Some(cb) = &self.callbacks.on_menu_action {
            let id = format!(
                "{WINDOW_FAN_SELECT_PREFIX}{hwnd}:{}",
                u8::from(is_minimized)
            );
            cb(&id);
        }
        if let Some(cb) = &self.callbacks.on_dismiss {
            cb();
        }
    }

    /// Hydrates or replaces a single Window Fan card's thumbnail texture in place (zero reopen
    /// animation or generation bump) when the background capture worker completes.
    /// Returns `true` if a matching card was found and updated.
    pub fn update_window_fan_thumbnail(&mut self, hwnd: isize, thumbnail: RgbaImage) -> bool {
        if !thumbnail.is_valid() {
            return false;
        }
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        let Some(card) = windows.iter_mut().find(|c| c.hwnd == hwnd) else {
            return false;
        };
        let px = self.window_fan_thumbs.entry(hwnd).or_default();
        px.set(thumbnail.width, thumbnail.height, thumbnail.rgba.clone());
        if card.aspect_ratio_milli.is_none() && card.thumbnail.is_none() {
            card.aspect_ratio_milli = Some((WINDOW_FAN_ARC_DEFAULT_ASPECT * 1000.0).round() as u16);
        }
        card.thumbnail = Some(thumbnail);
        true
    }

    /// Replaces the card list of an already-open [`PopoverContent::WindowFan`] in place while
    /// preserving active textures and avoiding entrance re-animation.
    pub fn update_window_fan_cards(&mut self, next_windows: Vec<WindowFanCard>) -> bool {
        let PopoverContent::WindowFan {
            ref mut windows, ..
        } = self.content
        else {
            return false;
        };
        *windows = next_windows;
        self.sync_window_fan_textures();
        self.sync_window_fan_motion_slots(false);
        true
    }

    /// Hit-tests `(local_x_dip, local_y_dip)` in popover-window DIPs against any active
    /// [`PopoverContent::WindowFan`] cards after subtracting [`Self::shadow_margin_dip`].
    pub fn hit_test_window_fan_card_at(
        &self,
        local_x_dip: f32,
        local_y_dip: f32,
    ) -> Option<WindowFanCardHit> {
        let m = self.shadow_margin_dip.max(0.0);
        let lifts = self.window_fan_lifts_pos();
        hit_test_window_fan_card_with_motion(
            &self.content,
            &lifts,
            self.window_fan_top,
            local_x_dip - m,
            local_y_dip - m,
        )
    }

    pub(crate) fn window_fan_lifts_pos(&self) -> Vec<f32> {
        self.window_fan_lifts.iter().map(|s| s.pos).collect()
    }

    fn sync_window_fan_motion_slots(&mut self, reset_open: bool) {
        let count = match &self.content {
            PopoverContent::WindowFan { windows, .. } => windows.len().min(WINDOW_FAN_MAX_CARDS),
            _ => 0,
        };
        if count == 0 {
            self.window_fan_lifts.clear();
            self.window_fan_hovered = None;
            self.window_fan_top = None;
            self.window_fan_last_step_now = 0.0;
            self.window_fan_open.snap_to(1.0);
            return;
        }
        if reset_open {
            self.window_fan_hovered = None;
            self.window_fan_top = None;
            self.window_fan_last_step_now = 0.0;
            self.window_fan_lifts = vec![AnalyticSpring1D::normalized(0.0); count];
            if self.reduce_motion {
                self.window_fan_open.snap_to(1.0);
            } else {
                self.window_fan_open.snap_to(0.0);
                self.window_fan_open.retarget(1.0);
            }
        } else {
            self.window_fan_lifts
                .resize(count, AnalyticSpring1D::normalized(0.0));
            if self.window_fan_hovered.is_some_and(|i| i >= count) {
                self.window_fan_hovered = None;
            }
            if self.window_fan_top.is_some_and(|i| i >= count) {
                self.window_fan_top = None;
            }
        }
    }

    /// Updates anti-oscillation hover focus inside an open [`PopoverContent::WindowFan`].
    pub fn update_window_fan_pointer(
        &mut self,
        stage_x_dip: f32,
        stage_y_dip: f32,
        tx: Option<&mut Tx>,
    ) -> bool {
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            return false;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        if visible.is_empty() {
            return false;
        }
        let layout = compute_window_fan_arc_layout(visible);
        let lifts = self.window_fan_lifts_pos();
        let next = hover_card_at(&layout, &lifts, self.window_fan_hovered, stage_x_dip, stage_y_dip);
        if next == self.window_fan_hovered {
            return false;
        }
        self.window_fan_hovered = next;
        if let Some(i) = next {
            self.window_fan_top = Some(i);
        }
        for (i, spring) in self.window_fan_lifts.iter_mut().enumerate() {
            let target = if next == Some(i) { 1.0 } else { 0.0 };
            spring.set_target_with_motion(target, self.reduce_motion);
        }
        self.window_fan_last_step_now = 0.0;
        if let Some(t) = tx {
            t.wake_after(std::time::Duration::ZERO);
        }
        true
    }

    /// Clears hover focus inside [`PopoverContent::WindowFan`] while letting elevated `top` settle.
    pub fn clear_window_fan_hover(&mut self, tx: Option<&mut Tx>) -> bool {
        if self.window_fan_hovered.is_none() {
            return false;
        }
        self.window_fan_hovered = None;
        for spring in &mut self.window_fan_lifts {
            spring.set_target_with_motion(0.0, self.reduce_motion);
        }
        if self.reduce_motion {
            self.window_fan_top = None;
        }
        if let Some(t) = tx {
            t.wake_after(std::time::Duration::ZERO);
        }
        true
    }

    /// Snaps a specific fan card to its lifted & top-ordered hover state (for snapshot scenes).
    pub fn snap_window_fan_hovered_for_scene(&mut self, idx: Option<usize>) {
        self.snap_open_settled();
        let count = self.window_fan_lifts.len();
        let valid = idx.filter(|&i| i < count);
        self.window_fan_hovered = valid;
        self.window_fan_top = valid;
        for (i, spring) in self.window_fan_lifts.iter_mut().enumerate() {
            spring.snap_to(if valid == Some(i) { 1.0 } else { 0.0 });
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

    pub(crate) fn step_window_fan_springs(&mut self, now: f64, fallback_dt: f32) -> (bool, bool) {
        if !matches!(self.content, PopoverContent::WindowFan { .. }) {
            return (false, false);
        }
        let open_moving = !self.window_fan_open.settled;
        let lift_moving = self.window_fan_lifts.iter().any(|s| !s.settled);
        if !open_moving && !lift_moving {
            if self.window_fan_hovered.is_none()
                && self
                    .window_fan_top
                    .is_some_and(|i| self.window_fan_lifts.get(i).is_none_or(|s| s.pos <= 0.005))
            {
                self.window_fan_top = None;
                return (true, false);
            }
            return (false, false);
        }
        let step_dt = if self.window_fan_last_step_now > 0.0 && now > self.window_fan_last_step_now
        {
            (now - self.window_fan_last_step_now).clamp(1.0 / 360.0, 0.05) as f32
        } else {
            fallback_dt
        };
        let mut changed = false;
        if open_moving {
            changed |=
                self.window_fan_open
                    .step_with_motion(SPRING_WINDOW_FAN_OPEN, step_dt, self.reduce_motion);
        }
        for spring in &mut self.window_fan_lifts {
            if !spring.settled {
                changed |= spring.step_with_motion(SPRING_WINDOW_FAN_LIFT, step_dt, self.reduce_motion);
            }
        }
        self.window_fan_last_step_now = now;
        if self.window_fan_hovered.is_none()
            && self
                .window_fan_top
                .is_some_and(|i| self.window_fan_lifts.get(i).is_none_or(|s| s.pos <= 0.005))
        {
            self.window_fan_top = None;
            changed = true;
        }
        let still_active =
            !self.window_fan_open.settled || self.window_fan_lifts.iter().any(|s| !s.settled);
        if !still_active {
            self.window_fan_last_step_now = 0.0;
        }
        (changed, still_active)
    }

    fn sync_window_fan_textures(&mut self) {
        let PopoverContent::WindowFan { ref windows, .. } = self.content else {
            self.window_fan_thumbs.clear();
            self.window_fan_icons.clear();
            return;
        };
        let visible = &windows[..windows.len().min(WINDOW_FAN_MAX_CARDS)];
        let live_hwnds: std::collections::HashSet<isize> = visible.iter().map(|c| c.hwnd).collect();
        self.window_fan_thumbs
            .retain(|hwnd, _| live_hwnds.contains(hwnd));
        self.window_fan_icons
            .retain(|hwnd, _| live_hwnds.contains(hwnd));

        for card in visible {
            if let Some(ref thumb) = card.thumbnail
                && thumb.is_valid()
            {
                let px = self.window_fan_thumbs.entry(card.hwnd).or_default();
                px.set(thumb.width, thumb.height, thumb.rgba.clone());
            } else {
                self.window_fan_thumbs.remove(&card.hwnd);
            }

            if let Some(ref icon_img) = card.app_icon
                && icon_img.is_valid()
            {
                let px = self.window_fan_icons.entry(card.hwnd).or_default();
                let _ = load_straight_rgba(
                    px,
                    icon_img.width,
                    icon_img.height,
                    icon_img.rgba.clone(),
                );
            } else {
                self.window_fan_icons.remove(&card.hwnd);
            }
        }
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
