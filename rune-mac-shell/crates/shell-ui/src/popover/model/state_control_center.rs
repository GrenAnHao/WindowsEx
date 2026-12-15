use std::time::Duration;

use rune::{Drag, Phase, Pixels, TextEdit, Tx, WheelEvent};

use crate::state::load_straight_rgba_unpadded;
use crate::tokens::{CC_GESTURE_CLICK_SLOP_DIP, CC_PULL_DOWN_OPEN_THRESHOLD_DIP};

use super::super::layout::default_cc_sheet_origin_rect;
use super::content::{PopoverContent, RgbaImage};
use super::control_center::{
    CcRowGestureState, ControlCenterHitZone, ControlCenterSheetKind, ControlCenterSliderKind,
    ControlCenterState, NetworkMenuTab,
};
use super::state::PopoverState;

fn hash_rgba_image(img: &RgbaImage) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in img
        .width
        .to_le_bytes()
        .iter()
        .chain(img.height.to_le_bytes().iter())
        .chain(img.rgba.iter())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h.max(1)
}

impl PopoverState {
    pub(crate) fn control_center_ref(&self) -> Option<&ControlCenterState> {
        match &self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&net.cc),
            _ => None,
        }
    }

    pub(crate) fn control_center_mut(&mut self) -> Option<&mut ControlCenterState> {
        match &mut self.content {
            PopoverContent::ControlCenter(cc) => Some(cc),
            PopoverContent::NetworkMenu(net) => Some(&mut net.cc),
            _ => None,
        }
    }

    /// Marks whether an active Control Center volume-slider pointer drag is locking all other controls.
    pub fn set_active_slider_drag(&mut self, active: bool) {
        self.active_slider_drag = active;
        if active {
            if self.active_slider_target.is_none() {
                self.active_slider_target = Some(ControlCenterSliderKind::Volume);
            }
        } else {
            self.active_slider_target = None;
        }
    }

    /// Returns the laid-out Control Center Volume slider rect `(x, y, w, h)` in window DIPs
    /// (offset by [`Self::shadow_margin_dip`]), or `None` when not showing Control Center or not laid out.
    pub fn volume_slider_rect_in_window_dip(&self) -> Option<(f32, f32, f32, f32)> {
        if !matches!(self.content, PopoverContent::ControlCenter(_)) {
            return None;
        }
        let (x, y, w, h) = self.volume_slider_card_rect_dip?;
        let m = self.shadow_margin_dip.max(0.0);
        Some((x + m, y + m, w, h))
    }

    /// Maps `window_x_dip` across the Control Center Volume slider track into `[0.0, 1.0]`.
    pub fn volume_scalar_from_window_x_dip(&self, window_x_dip: f32) -> Option<f32> {
        if !window_x_dip.is_finite() {
            return None;
        }
        let (rx, _ry, rw, _rh) = self.volume_slider_rect_in_window_dip()?;
        let thumb_size = 20.0_f32;
        let thumb_inset = 2.0_f32;
        let min_center = rx + thumb_inset + thumb_size * 0.5;
        let span = (rw - thumb_size - thumb_inset * 2.0).max(1.0);
        Some(((window_x_dip - min_center) / span).clamp(0.0, 1.0))
    }

    pub(in crate::popover) fn apply_volume_from_fraction(&mut self, fraction: f32) {
        let vol = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.volume_percent == vol && cc.is_muted == (vol == 0) {
                changed = false;
            } else {
                cc.volume_percent = vol;
                cc.is_muted = vol == 0;
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_volume_change {
            cb(vol);
        }
    }

    pub(in crate::popover) fn apply_brightness_from_fraction(&mut self, fraction: f32) {
        let pct = (fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut changed = true;
        if let PopoverContent::ControlCenter(cc) = &mut self.content {
            if cc.brightness_percent == Some(pct) {
                changed = false;
            } else {
                cc.brightness_percent = Some(pct);
            }
        }
        if changed && let Some(cb) = &self.callbacks.on_brightness_change {
            cb(pct);
        }
    }

    pub(crate) fn reset_cc_sheet_state(&mut self, notify_callbacks: bool) {
        let had_sheet = self.active_floating_sheet.is_some();
        let had_pw = self.wifi_password_target_ssid.is_some();
        self.active_floating_sheet = None;
        self.sheet_render_kind = None;
        self.sheet_anim.snap_to(0.0);
        self.sheet_last_step_now = 0.0;
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_row_gesture = None;
        self.cc_pull_preview = None;
        self.cc_copied_ip_flash = None;
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_callbacks {
            if had_pw && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
                cb(false);
            }
            if had_sheet && let Some(cb) = &self.callbacks.on_cc_sheet_changed {
                cb(None);
            }
        }
    }

    /// Returns `true` when Control Center currently has an inline Wi-Fi password input open.
    #[inline]
    pub fn is_wifi_password_open(&self) -> bool {
        self.wifi_password_target_ssid.is_some()
    }

    /// Opens an iOS-style morphing floating sheet (`Wired` / `Wifi` / `Bluetooth` / `Sound`)
    /// anchored from its Bento row rect with spring `response = 0.22s, zeta = 0.94`.
    pub fn open_cc_floating_sheet(&mut self, kind: ControlCenterSheetKind, tx: Option<&mut Tx>) {
        let origin = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.sheet_origin_rect_dip = origin;
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.cc_hovered_circle = None;
        self.cc_hovered_outer = None;
        self.cc_pressed_circle = None;
        self.cc_pull_preview = None;
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        self.sheet_anim.retarget(1.0);
        self.sheet_last_step_now = 0.0;
        if let Some(t) = tx {
            t.instant();
            t.wake_after(Duration::ZERO);
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Switches directly between `[ 无线网络 | 有线网络 ]` inside the open network floating sheet
    /// or standalone MenuBar Network Switcher without closing or flickering.
    pub fn switch_cc_network_sheet(&mut self, kind: ControlCenterSheetKind) {
        if !matches!(
            kind,
            ControlCenterSheetKind::Wired | ControlCenterSheetKind::Wifi
        ) {
            return;
        }
        if let PopoverContent::NetworkMenu(ref mut net) = self.content {
            let next_tab = match kind {
                ControlCenterSheetKind::Wired => NetworkMenuTab::Wired,
                ControlCenterSheetKind::Wifi => NetworkMenuTab::Wifi,
                _ => return,
            };
            let changed = net.active_tab != next_tab;
            net.active_tab = next_tab;
            if kind != ControlCenterSheetKind::Wifi {
                self.close_wifi_password(true);
            }
            if changed
                && let Some(cb) = &self.callbacks.on_cc_sheet_changed
            {
                cb(Some(kind));
            }
            return;
        }
        if let Some(origin) = self.cc_row_rects_dip.get(&kind).copied() {
            self.sheet_origin_rect_dip = origin;
        }
        let prev = self.active_floating_sheet;
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        if kind != ControlCenterSheetKind::Wifi {
            self.close_wifi_password(true);
        }
        if prev != Some(kind)
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(Some(kind));
        }
    }

    /// Smoothly collapses the active iOS floating sheet back to the Control Center Bento grid.
    pub fn close_cc_floating_sheet(&mut self, tx: Option<&mut Tx>) {
        self.close_wifi_password(true);
        let prev = self.active_floating_sheet.take();
        self.sheet_push_up_dy = 0.0;
        self.cc_pull_preview = None;
        self.sheet_anim.retarget(0.0);
        self.sheet_last_step_now = 0.0;
        if let Some(t) = tx {
            t.instant();
            t.wake_after(Duration::ZERO);
        }
        if prev.is_some()
            && let Some(cb) = &self.callbacks.on_cc_sheet_changed
        {
            cb(None);
        }
    }

    /// Immediately opens and settles a Control Center floating sheet (`pos = 1.0`, zero in-flight
    /// spring) for deterministic headless `--snap` exports and unit tests.
    pub fn snap_cc_floating_sheet_settled(&mut self, kind: ControlCenterSheetKind) {
        self.sheet_origin_rect_dip = self
            .cc_row_rects_dip
            .get(&kind)
            .copied()
            .unwrap_or_else(|| default_cc_sheet_origin_rect(kind));
        self.active_floating_sheet = Some(kind);
        self.sheet_render_kind = Some(kind);
        self.sheet_push_up_dy = 0.0;
        self.sheet_anim.snap_to(1.0);
        self.sheet_last_step_now = 0.0;
    }

    /// Opens the inline Wi-Fi password input drawer beneath `ssid`.
    pub fn open_wifi_password_for(
        &mut self,
        ssid: String,
        security_tag: String,
        cipher_tag: String,
        interface_guid_u128: u128,
        tx: Option<&mut Tx>,
    ) {
        self.wifi_password_target_ssid = Some(ssid);
        self.wifi_password_target_security = security_tag;
        self.wifi_password_target_cipher = cipher_tag;
        self.wifi_password_target_guid = interface_guid_u128;
        self.wifi_password_edit.clear();
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if let Some(t) = tx {
            t.focus("cc-wifi-password-input", true);
        }
        if let Some(cb) = &self.callbacks.on_wifi_password_focus_changed {
            cb(true);
        }
    }

    /// Pre-populates the inline Wi-Fi password drawer for deterministic `--snap` snapshots.
    pub fn snap_wifi_password_drawer_open(
        &mut self,
        ssid: impl Into<String>,
        security_tag: impl Into<String>,
        cipher_tag: impl Into<String>,
        sample_password: &str,
        error_hint: Option<String>,
    ) {
        self.wifi_password_target_ssid = Some(ssid.into());
        self.wifi_password_target_security = security_tag.into();
        self.wifi_password_target_cipher = cipher_tag.into();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit = TextEdit::new(sample_password);
        self.wifi_password_edit.set_single_line(true);
        self.wifi_password_edit.set_secure(true);
        self.wifi_password_revealed = false;
        self.wifi_password_error = error_hint;
    }

    /// Closes the inline Wi-Fi password input drawer and wipes its memory buffer cleanly.
    pub fn close_wifi_password(&mut self, notify_focus: bool) {
        let was_open = self.wifi_password_target_ssid.is_some();
        self.wifi_password_target_ssid = None;
        self.wifi_password_target_security.clear();
        self.wifi_password_target_cipher.clear();
        self.wifi_password_target_guid = 0;
        self.wifi_password_edit.clear();
        self.wifi_password_revealed = false;
        self.wifi_password_error = None;
        if notify_focus
            && was_open
            && let Some(cb) = &self.callbacks.on_wifi_password_focus_changed
        {
            cb(false);
        }
    }

    /// Submits the inline Wi-Fi password, immediately zeroizing temporary secret buffers.
    pub fn submit_wifi_password(&mut self) {
        let Some(ssid) = self.wifi_password_target_ssid.clone() else {
            return;
        };
        let mut pw_bytes = self.wifi_password_edit.text.as_bytes().to_vec();
        if pw_bytes.len() < 8
            && !self.wifi_password_target_security.eq_ignore_ascii_case("open")
        {
            pw_bytes.fill(0);
            self.wifi_password_error =
                Some(self.locale.strings().cc_wifi_password_too_short.to_string());
            return;
        }
        let security = self.wifi_password_target_security.clone();
        let cipher = self.wifi_password_target_cipher.clone();
        let guid = self.wifi_password_target_guid;
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_connecting_ssid = Some(ssid.clone());
            inner.wifi_status_error = None;
        }
        if let Some(cb) = &self.callbacks.on_wifi_connect_password {
            cb(&ssid, &pw_bytes, &security, &cipher, guid);
        }
        pw_bytes.fill(0);
        self.close_wifi_password(true);
    }

    pub(crate) fn trigger_wired_circle_toggle(&mut self, tx: Option<&mut Tx>) {
        let (if_index, target_enable) = match self.control_center_ref() {
            Some(inner) => {
                if let Some(primary) = inner
                    .ethernet_adapters
                    .iter()
                    .find(|a| a.connected)
                    .or_else(|| inner.ethernet_adapters.first())
                {
                    (primary.interface_index, !primary.admin_enabled)
                } else {
                    (0, !inner.ethernet_admin_enabled)
                }
            }
            None => return,
        };
        if let Some(cb) = &self.callbacks.on_toggle_wired {
            cb(if_index, target_enable);
        } else {
            // Standard-user or unit fallback without elevated toggle callback:
            // show admin hint inside the Wired view (never jump directly to Settings!).
            if let Some(inner) = self.control_center_mut() {
                let strings = inner.locale.strings();
                inner.wired_permission_hint = Some(strings.cc_wired_admin_hint.to_string());
            }
            if matches!(self.content, PopoverContent::NetworkMenu(_)) {
                self.switch_cc_network_sheet(ControlCenterSheetKind::Wired);
            } else {
                self.open_cc_floating_sheet(ControlCenterSheetKind::Wired, tx);
            }
        }
    }

    pub(crate) fn trigger_wifi_circle_toggle(&mut self) {
        let adapter_present = self
            .control_center_ref()
            .is_some_and(|inner| inner.wifi_adapter_present);
        if !adapter_present {
            // Desktop without physical WLAN adapter: damped press feedback only, zero jump/open.
            return;
        }
        if let Some(inner) = self.control_center_mut() {
            inner.wifi_radio_on = !inner.wifi_radio_on;
            if !inner.wifi_radio_on {
                inner.wifi_connected = false;
                inner.wifi_signal_bars = None;
                inner.wifi_connecting_ssid = None;
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_wifi {
            cb();
        }
    }

    pub(crate) fn trigger_bluetooth_circle_toggle(&mut self) {
        let available = matches!(
            &self.content,
            PopoverContent::ControlCenter(inner) if inner.bluetooth_available
        );
        if !available {
            return;
        }
        if let PopoverContent::ControlCenter(inner) = &mut self.content {
            inner.bluetooth_enabled = !inner.bluetooth_enabled;
            if !inner.bluetooth_enabled {
                for dev in &mut inner.bluetooth_paired_devices {
                    dev.is_connected = false;
                    dev.is_connecting = false;
                }
            }
        }
        if let Some(cb) = &self.callbacks.on_toggle_bluetooth {
            cb();
        }
    }

    pub(crate) fn handle_cc_row_drag(
        &mut self,
        kind: ControlCenterSheetKind,
        start_zone: ControlCenterHitZone,
        d: &mut Drag,
        tx: &mut Tx,
    ) {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return;
        }
        match d.phase {
            Phase::Down => {
                if start_zone == ControlCenterHitZone::CircleToggleZone {
                    self.cc_pressed_circle = Some(kind);
                }
                self.cc_row_gesture = Some(CcRowGestureState {
                    target: kind,
                    start_zone,
                    moved_max: 0.0,
                    promoted_to_pull: false,
                    triggered_sheet: false,
                });
                self.cc_pull_preview = None;
            }
            Phase::Move => {
                let dist = d.dx.hypot(d.dy);
                let mut should_open = false;
                if let Some(ref mut g) = self.cc_row_gesture
                    && g.target == kind
                {
                    g.moved_max = g.moved_max.max(dist);
                    if d.dy > 0.0 {
                        if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP && !g.triggered_sheet {
                            g.promoted_to_pull = true;
                            g.triggered_sheet = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview = None;
                            should_open = true;
                        } else if d.dy > 1.5 {
                            g.promoted_to_pull = true;
                            self.cc_pressed_circle = None;
                            self.cc_pull_preview =
                                Some((kind, d.dy.clamp(0.0, CC_PULL_DOWN_OPEN_THRESHOLD_DIP)));
                        }
                    } else if g.moved_max >= CC_GESTURE_CLICK_SLOP_DIP {
                        self.cc_pressed_circle = None;
                    }
                }
                if should_open {
                    self.open_cc_floating_sheet(kind, Some(tx));
                }
            }
            Phase::Up => {
                self.cc_pressed_circle = None;
                self.cc_pull_preview = None;
                let gesture = self.cc_row_gesture.take();
                if d.cancelled() {
                    return;
                }
                let (zone, moved_max, promoted, triggered) = match gesture {
                    Some(g) if g.target == kind => (
                        g.start_zone,
                        g.moved_max.max(d.dx.hypot(d.dy)),
                        g.promoted_to_pull,
                        g.triggered_sheet,
                    ),
                    _ => (start_zone, d.dx.hypot(d.dy), false, false),
                };
                if triggered {
                    return;
                }
                if d.dy >= CC_PULL_DOWN_OPEN_THRESHOLD_DIP {
                    self.open_cc_floating_sheet(kind, Some(tx));
                    return;
                }
                if !promoted && moved_max < CC_GESTURE_CLICK_SLOP_DIP {
                    match zone {
                        ControlCenterHitZone::CircleToggleZone => match kind {
                            ControlCenterSheetKind::Wired => {
                                self.trigger_wired_circle_toggle(Some(tx));
                            }
                            ControlCenterSheetKind::Wifi => {
                                self.trigger_wifi_circle_toggle();
                            }
                            ControlCenterSheetKind::Bluetooth => {
                                self.trigger_bluetooth_circle_toggle();
                            }
                            ControlCenterSheetKind::Sound => {
                                if let PopoverContent::ControlCenter(inner) = &mut self.content {
                                    inner.is_muted = !inner.is_muted;
                                }
                                if let Some(cb) = &self.callbacks.on_toggle_mute {
                                    cb();
                                }
                            }
                            ControlCenterSheetKind::StageManager => {
                                if let PopoverContent::ControlCenter(inner) = &mut self.content
                                    && let Some(ref mut cfg) = inner.stage_manager
                                {
                                    cfg.enabled = !cfg.enabled;
                                }
                                if let Some(cb) = &self.callbacks.on_toggle_stage_manager {
                                    cb();
                                }
                            }
                            ControlCenterSheetKind::VisualEffects => {
                                if let PopoverContent::ControlCenter(inner) = &mut self.content {
                                    inner.reduce_motion = !inner.reduce_motion;
                                    self.reduce_motion = inner.reduce_motion;
                                }
                                if let Some(cb) = &self.callbacks.on_toggle_reduce_motion {
                                    cb();
                                }
                            }
                        },
                        ControlCenterHitZone::OuterExpandZone => {
                            self.open_cc_floating_sheet(kind, Some(tx));
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn handle_cc_row_wheel(
        &mut self,
        kind: ControlCenterSheetKind,
        ev: WheelEvent,
        tx: &mut Tx,
    ) -> bool {
        if self.active_slider_drag || self.active_floating_sheet.is_some() {
            return false;
        }
        // Negative `WheelEvent::dy` = downward scroll/trackpad pull gesture.
        if ev.dy <= -8.0 {
            self.open_cc_floating_sheet(kind, Some(tx));
            return true;
        }
        false
    }

    pub(crate) fn sync_cc_media_artwork(&mut self) {
        let img_opt = match &self.content {
            PopoverContent::ControlCenter(cc) => cc.media_artwork.as_ref().filter(|i| i.is_valid()),
            _ => None,
        };
        let Some(img) = img_opt else {
            self.cc_media_artwork = None;
            self.cc_media_artwork_hash = 0;
            return;
        };
        let hash = hash_rgba_image(img);
        if self.cc_media_artwork_hash == hash && self.cc_media_artwork.is_some() {
            return;
        }
        let px = self.cc_media_artwork.get_or_insert_with(Pixels::new);
        if load_straight_rgba_unpadded(px, img.width, img.height, img.rgba.clone()) {
            self.cc_media_artwork_hash = hash;
        } else {
            self.cc_media_artwork = None;
            self.cc_media_artwork_hash = 0;
        }
    }

    #[inline]
    pub(crate) fn cc_media_artwork_texture(&self) -> (Option<&Pixels>, u64) {
        (self.cc_media_artwork.as_ref(), self.cc_media_artwork_hash)
    }
}
