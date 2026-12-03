//! MenuBar wallpaper contrast adaptation, network tooltip formatting, menu session FSM bridge,
//! volume/brightness/radio/media Control Center actions, and `VolumeOverrideTracker`.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use shell_ui::{PopoverContent, UiLocale, next_light_wallpaper_top_for_luma};
use shell_win32::{
    DragTarget, MenuSessionAction, MenuSessionEvent, MenuSessionState, MenuSessionTrigger,
    capture_desktop_wallpaper_bgra, compute_bgra_mean_luma, request_master_volume_with_mute_async,
    request_mute_async,
};

use super::dock::compute_wallpaper_bottom_strip_luma;
use super::runtime::ShellRuntime;

/// Computes mean BT.709 luminance `[0.0, 1.0]` over the top 12% strip of a top-down 32bpp
/// `BGRA` wallpaper buffer (`width x height`), matching the region directly behind the MenuBar.
pub fn compute_wallpaper_top_strip_luma(bgra: &[u8], width: u32, height: u32) -> Option<f32> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let total_bytes = row_bytes.checked_mul(height as usize)?;
    if bgra.len() < total_bytes {
        return None;
    }
    let strip_rows = ((height as f32 * 0.12).ceil() as usize).clamp(1, height as usize);
    let end_byte = strip_rows.checked_mul(row_bytes)?;
    Some(compute_bgra_mean_luma(&bgra[..end_byte]))
}


/// Post-release Core Audio poll suppression duration (`300ms`) so stale COM volume readbacks
/// never overwrite an interactive Control Center slider drag or keyboard/wheel step.
pub const VOLUME_USER_OVERRIDE_MS: u64 = 300;

/// Tracks optimistic user audio edits (`volume_percent`, `is_muted`) and a `300ms` suppression
/// deadline for stale polled COM audio updates.
#[derive(Debug, Default, Clone)]
pub struct VolumeOverrideTracker {
    pub optimistic_volume: Option<(u8, bool)>,
    pub volume_user_override_until: Option<Instant>,
}

impl VolumeOverrideTracker {
    pub fn record_user_override(&mut self, pct: u8, muted: bool, now: Instant) {
        self.optimistic_volume = Some((pct.min(100), muted));
        self.volume_user_override_until =
            Some(now + Duration::from_millis(VOLUME_USER_OVERRIDE_MS));
    }

    pub fn should_accept_polled(&mut self, active_drag: Option<DragTarget>, now: Instant) -> bool {
        if active_drag == Some(DragTarget::VolumeSlider) {
            return false;
        }
        if let Some(until) = self.volume_user_override_until {
            if now < until {
                return false;
            }
            self.volume_user_override_until = None;
            self.optimistic_volume = None;
        }
        true
    }
}


impl ShellRuntime {
    #[inline]
    pub fn is_menubar_light_wallpaper(&self) -> bool {
        self.menubar_light_wallpaper.load(Ordering::Acquire)
    }

    /// Applies wallpaper top-strip luminance `mean_luma` via `> 0.56` / `<= 0.48` hysteresis,
    /// updating `MenuBarState::light_wallpaper_top` across all MenuBars so `TahoeTransparent` ink
    /// adapts cleanly.
    pub fn update_menubar_wallpaper_contrast_for_luma(&self, mean_luma: f32) -> bool {
        let prev = self.menubar_light_wallpaper.load(Ordering::Acquire);
        let next = next_light_wallpaper_top_for_luma(prev, mean_luma);
        self.menubar_light_wallpaper.store(next, Ordering::Release);
        self.broadcast_to_all_menubars_if_tx(move |state, tx| {
            let before = state.light_wallpaper_top;
            let after = state.update_wallpaper_top_contrast_for_luma(mean_luma);
            if before != after && state.polarity_animating() {
                tx.wake_after(std::time::Duration::ZERO);
            }
            before != after
        });
        if prev != next {
            self.wake_all_menubar_surfaces();
        }
        next
    }

    /// Samples the live desktop wallpaper once (`capture_desktop_wallpaper_bgra` +
    /// `compute_bgra_mean_luma`) and updates both top-strip MenuBar adaptive ink and bottom-strip
    /// contrast-adaptive Dock running dots with zero polling.
    pub fn sample_wallpaper_dot_contrast(&self) -> Option<bool> {
        const SAMPLE_W: u32 = 160;
        const SAMPLE_H: u32 = 90;
        let bgra = capture_desktop_wallpaper_bgra(SAMPLE_W, SAMPLE_H)?;
        if let Some(top_luma) = compute_wallpaper_top_strip_luma(&bgra, SAMPLE_W, SAMPLE_H) {
            let _ = self.update_menubar_wallpaper_contrast_for_luma(top_luma);
        }
        let luma = compute_wallpaper_bottom_strip_luma(&bgra, SAMPLE_W, SAMPLE_H)?;
        Some(self.update_running_dot_contrast_for_luma(luma))
    }


    /// Drives the zero-millisecond MenuBar/Popover [`MenuSessionFsm`] under lock.
    pub fn handle_menu_session(&self, event: MenuSessionEvent) -> MenuSessionAction {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .handle(event)
    }

    /// Returns the current [`MenuSessionState`] snapshot.
    pub fn menu_session_state(&self) -> MenuSessionState {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state()
    }

    /// Returns `true` when external outside clicks / Escape may dismiss an active menu
    /// (`MenuSessionFsm::is_outside_dismiss_allowed`). Returns `false` during `OpeningPress`
    /// or active `DragTarget::VolumeSlider` capture.
    pub fn is_outside_dismiss_allowed(&self) -> bool {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_outside_dismiss_allowed()
    }

    /// Returns the active [`DragTarget`] held inside [`MenuSessionFsm`], if any.
    pub fn menu_session_active_drag(&self) -> Option<DragTarget> {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_drag()
    }

    /// Returns the active [`MenuSessionTrigger`] when `MenuSessionFsm` has an open menu.
    pub fn active_menu_session_trigger(&self) -> Option<MenuSessionTrigger> {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_trigger()
    }

    /// Forces `MenuSessionFsm` back to [`MenuSessionState::Idle`] and clears any active drag target.
    pub fn force_close_menu_session(&self) {
        if let Ok(mut fsm) = self.menu_session.lock() {
            fsm.force_close();
        }
    }

    fn sync_audio_into_ui(&self, vol: u8, muted: bool) {
        self.broadcast_to_all_menubars_if(move |state| {
            if state.volume_percent == vol && state.is_muted == muted {
                false
            } else {
                state.volume_percent = vol;
                state.is_muted = muted;
                true
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if let PopoverContent::ControlCenter(ref mut cc) = state.content
                && (cc.volume_percent != vol || cc.is_muted != muted)
            {
                cc.volume_percent = vol;
                cc.is_muted = muted;
                return true;
            }
            false
        });
    }

    /// Applies user-initiated volume input (`scalar` in `0.0..=1.0`), immediately updates MenuBar
    /// & Control Center UI, refreshes the `300ms` stale-poll suppression deadline, and dispatches a
    /// non-blocking `AUDIO_ACTOR` update via [`request_master_volume_with_mute_async`].
    pub fn apply_user_volume_input(&self, scalar: f32, unmute_if_positive: bool) {
        let clamped = if scalar.is_finite() {
            scalar.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = (clamped * 100.0).round().clamp(0.0, 100.0) as u8;
        let cur_muted = self
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_muted;
        let (ui_muted, mute_cmd) = if pct == 0 {
            (true, Some(true))
        } else if unmute_if_positive {
            (false, Some(false))
        } else {
            (cur_muted, None)
        };
        {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.record_user_override(pct, ui_muted, Instant::now());
        }
        {
            let mut guard = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.volume_percent = Some(pct);
            guard.is_muted = ui_muted;
        }
        self.sync_audio_into_ui(pct, ui_muted);
        if !self.is_headless {
            if let Some(hub) = self.os_services_hub() {
                if pct == 0 {
                    hub.set_volume_scalar(0.0);
                    hub.set_muted(true);
                } else {
                    // `set_volume_scalar` self-heals cached `IAudioEndpointVolume` and calls
                    // `SetMute(false, null())` automatically when scalar > 0.
                    hub.set_volume_scalar(clamped);
                    if let Some(true) = mute_cmd {
                        hub.set_muted(true);
                    }
                }
            } else {
                request_master_volume_with_mute_async(clamped, mute_cmd);
            }
        }
    }

    /// Applies a relative percentage delta (e.g. MenuBar volume scroll) through the optimistic
    /// override & non-blocking `AUDIO_ACTOR` pipeline, returning `(pct, muted)`.
    pub fn apply_user_volume_delta(&self, delta_percent: i8) -> (u8, bool) {
        let cur = self
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .volume_percent
            .unwrap_or(50);
        let next_pct = (i32::from(cur) + i32::from(delta_percent)).clamp(0, 100) as u8;
        let scalar = f32::from(next_pct) / 100.0;
        self.apply_user_volume_input(scalar, next_pct > 0);
        (next_pct, next_pct == 0)
    }

    /// Flips mute optimistically with a `300ms` poll-suppression window and sends
    /// [`request_mute_async`] without blocking the UI thread.
    pub fn apply_user_mute_toggle(&self) -> (u8, bool) {
        let (pct, next_muted) = {
            let guard = self
                .last_system_status
                .read()
                .unwrap_or_else(|e| e.into_inner());
            (guard.volume_percent.unwrap_or(0), !guard.is_muted)
        };
        {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.record_user_override(pct, next_muted, Instant::now());
        }
        {
            let mut guard = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_muted = next_muted;
        }
        self.sync_audio_into_ui(pct, next_muted);
        if !self.is_headless {
            if let Some(hub) = self.os_services_hub() {
                hub.set_muted(next_muted);
            } else {
                request_mute_async(next_muted);
            }
        }
        (pct, next_muted)
    }

    /// Returns `false` (ignoring stale polled COM volume/mute readbacks) whenever
    /// `active_drag == Some(DragTarget::VolumeSlider)` OR `Instant::now() < volume_user_override_until`.
    /// When allowed, clears any expired override, records `(pct, muted)` into
    /// `last_system_status`, and returns `true`.
    pub fn accept_polled_system_volume(&self, pct: u8, muted: bool) -> bool {
        let active_drag = self.menu_session_active_drag();
        let accepted = {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.should_accept_polled(active_drag, Instant::now())
        };
        if !accepted {
            return false;
        }
        let clamped = pct.min(100);
        let mut guard = self
            .last_system_status
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.volume_percent = Some(clamped);
        guard.is_muted = muted;
        true
    }

    /// Records the `HMONITOR` handle of the display on which Control Center was triggered so
    /// desktop DDC/CI brightness reads & writes target that exact physical monitor.
    pub fn set_control_center_active_hmonitor(&self, hmonitor: isize) {
        self.cc_active_hmonitor.store(hmonitor, Ordering::Release);
    }

    /// Returns the active Control Center `HMONITOR`, falling back to the primary monitor handle.
    pub fn control_center_active_hmonitor(&self) -> isize {
        let hmon = self.cc_active_hmonitor.load(Ordering::Acquire);
        if hmon != 0 {
            hmon
        } else {
            self.primary_monitor_id()
        }
    }

    /// Sets whether the Control Center secondary audio output switcher is expanded.
    pub fn set_sound_outputs_expanded(&self, expanded: bool) {
        self.cc_sound_outputs_expanded
            .store(expanded, Ordering::Release);
    }

    /// Toggles the Control Center secondary audio output switcher and returns the new state.
    #[allow(dead_code)]
    pub fn toggle_sound_outputs_expanded(&self) -> bool {
        let prev = self
            .cc_sound_outputs_expanded
            .fetch_xor(true, Ordering::AcqRel);
        !prev
    }

    /// Synchronizes the top MenuBar dual-stack network icon and live localized hover tooltip
    /// across all displays (`Wi-Fi connected` -> signal arcs > `Ethernet connected` -> RJ45 > `Disconnected`).
    pub fn sync_menubar_network_icon(&self) {
        let net = self
            .last_network_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let eth = self
            .last_ethernet_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let next_icon = shell_ui::resolve_menubar_network_icon(
            net.wifi_connected,
            net.signal_bars,
            eth.any_connected,
        );
        let next_tooltip = format_menubar_network_tooltip(self.locale(), &net, &eth);
        self.broadcast_to_all_menubars_if(move |state| {
            let mut changed = false;
            if state.network_icon != next_icon {
                state.network_icon = next_icon;
                changed = true;
            }
            if state.network_tooltip != next_tooltip {
                state.network_tooltip = next_tooltip.clone();
                changed = true;
            }
            changed
        });
    }

    /// Clears transient Control Center floating sheet scanning/hint states when Control Center closes.
    pub fn clear_cc_transient_sheet_state(&self) {
        self.cc_wifi_scanning.store(false, Ordering::Release);
        self.cc_bt_scanning_nearby.store(false, Ordering::Release);
        *self
            .cc_wired_permission_hint
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .cc_wifi_status_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .cc_bt_status_hint
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.cc_bt_connecting_ids
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Optimistically (`0ms`) switches the active audio output device in UI state, then invokes
    /// `IPolicyConfig::SetDefaultEndpoint` across all 3 Windows audio roles (`eConsole`,
    /// `eMultimedia`, `eCommunications`) on MTA and reconciles the real endpoint list afterwards.
    pub fn select_audio_output_device(&self, device_id: String) {
        if device_id.is_empty() {
            return;
        }
        let optimistic_ui_devices: Vec<shell_ui::AudioOutputDeviceItem> = {
            let mut guard = self
                .last_audio_outputs
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for dev in guard.iter_mut() {
                dev.is_default = dev.id == device_id;
            }
            guard
                .iter()
                .map(|d| shell_ui::AudioOutputDeviceItem {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    is_default: d.is_default,
                })
                .collect()
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.audio_output_devices != optimistic_ui_devices
                {
                    cc.audio_output_devices = optimistic_ui_devices;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_default_audio_output(device_id);
        } else {
            crate::os_services::set_default_output_device_async(device_id, |_, _, _| {});
        }
    }

    /// Optimistically (`0ms`) toggles Windows Night Light in UI state, then patches CloudStore
    /// `Data` on MTA (falling back to `ms-settings:nightlight` if unrecognized) and reconciles.
    pub fn toggle_night_light(&self) {
        let next = {
            let mut guard = self
                .last_night_light
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let target = !guard.unwrap_or(false);
            *guard = Some(target);
            target
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.night_light_enabled != Some(next)
                {
                    cc.night_light_enabled = Some(next);
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_night_light_enabled(next);
        } else {
            crate::os_services::set_night_light_enabled_async(next, |_| {});
        }
    }

    /// Optimistically (`0ms`) toggles Windows Energy Saver in UI state, then switches the active
    /// `powrprof.dll` power overlay scheme on MTA and reconciles.
    pub fn toggle_energy_saver(&self) {
        let next = {
            let mut guard = self
                .last_energy_saver
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let target = !guard.unwrap_or(false);
            *guard = Some(target);
            target
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.energy_saver_enabled != Some(next)
                {
                    cc.energy_saver_enabled = Some(next);
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_energy_saver_enabled(next);
        } else {
            crate::os_services::set_energy_saver_enabled_async(next, |_| {});
        }
    }

    /// Applies user-initiated display brightness (`0..=100`), updates `last_brightness` & open
    /// Control Center UI immediately (`0ms`), and schedules throttled 3-tier output (`\\.\LCD`
    /// IOCTL -> WMI -> `dxva2.dll` DDC/CI targeting `cc_active_hmonitor`).
    pub fn apply_user_brightness_input(&self, percent: u8) {
        let clamped = percent.min(100);
        self.last_brightness.store(clamped, Ordering::Release);
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.brightness_percent != Some(clamped)
                {
                    cc.brightness_percent = Some(clamped);
                    return true;
                }
                false
            });
        }
        if !self.is_headless {
            let hmon = self.control_center_active_hmonitor();
            crate::os_services::display_brightness::set_display_brightness_async(hmon, clamped);
        }
    }

    /// Refreshes cached Wi-Fi state via the unified Win11 24H2-safe `os_services::wifi` core and
    /// display brightness via the 3-tier `os_services::display_brightness` probe.
    #[allow(dead_code)]
    pub fn refresh_wifi_and_brightness(&self) {
        if self.is_headless {
            return;
        }
        let net = crate::os_services::read_network_status();
        let wifi_radio_on = net.wifi_radio_on || (net.is_wifi && net.connected);
        self.last_wifi_radio_on.store(wifi_radio_on, Ordering::Release);
        {
            let mut guard = self
                .last_network_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = net.clone();
        }
        {
            let mut legacy = self
                .last_wifi_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            legacy.connected = net.connected;
            legacy.has_adapter = net.has_wifi_adapter || net.is_wifi || net.is_ethernet;
            legacy.radio_on = wifi_radio_on;
            legacy.ssid = net.ssid.unwrap_or_default();
            legacy.signal_percent = net
                .signal_quality
                .unwrap_or_else(|| net.signal_bars.map(|b| b.saturating_mul(33).min(100)).unwrap_or(0));
        }
        self.refresh_brightness_only();
    }

    /// Refreshes display brightness for the active Control Center `HMONITOR` using the 3-tier
    /// `\\.\LCD` IOCTL -> WMI -> `dxva2.dll` DDC/CI probe (`u8::MAX` when unsupported).
    pub fn refresh_brightness_only(&self) {
        if self.is_headless {
            return;
        }
        let hmon = self.control_center_active_hmonitor();
        let encoded = crate::os_services::display_brightness::probe_display_brightness_for_monitor(hmon)
            .map(|snap| snap.percent.min(100))
            .unwrap_or(u8::MAX);
        self.last_brightness.store(encoded, Ordering::Release);
    }


    /// Optimistically (`0ms`) updates Wi-Fi radio UI state, then toggles the hardware radio via
    /// the two-step WinRT `Radio` -> `WlanSetInterface` fallback on MTA and reconciles afterwards.
    pub fn set_wifi_radio_enabled(&self, enabled: bool) {
        self.last_wifi_radio_on.store(enabled, Ordering::Release);
        {
            let mut net = self
                .last_network_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            net.wifi_radio_on = enabled;
            if !enabled {
                net.wifi_connected = false;
                if net.is_wifi {
                    net.connected = false;
                    net.signal_bars = None;
                    net.signal_quality = None;
                    net.link_state = crate::os_services::NetworkLinkState::Offline;
                }
            }
        }
        self.sync_menubar_network_icon();
        if self.is_control_center_open() || self.is_network_menu_open() {
            self.popover_handle.update_if(move |state, _| {
                let cc_opt = match &mut state.content {
                    PopoverContent::ControlCenter(cc) => Some(cc),
                    PopoverContent::NetworkMenu(net) => Some(&mut net.cc),
                    _ => None,
                };
                if let Some(cc) = cc_opt {
                    cc.wifi_radio_on = enabled;
                    if !enabled {
                        cc.wifi_connected = false;
                        cc.wifi_signal_bars = None;
                        if !cc.ethernet_connected {
                            cc.network_kind = shell_ui::ControlCenterNetworkKind::Offline;
                        }
                    }
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_wifi_enabled(enabled);
        } else {
            crate::os_services::set_wifi_radio_enabled_async(enabled, None);
        }
    }

    /// Optimistically (`0ms`) updates Bluetooth radio UI state, then toggles the hardware radio
    /// via WinRT `Radio` on MTA and reconciles afterwards.
    pub fn set_bluetooth_radio_enabled(&self, enabled: bool) {
        let available = {
            let mut bt = self
                .last_bluetooth_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if bt.available {
                bt.enabled = enabled;
            }
            bt.available
        };
        if available && self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.bluetooth_enabled != enabled
                {
                    cc.bluetooth_enabled = enabled;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_bluetooth_enabled(enabled);
        } else {
            crate::os_services::set_radio_enabled(
                crate::os_services::SystemRadioKind::Bluetooth,
                enabled,
            );
        }
    }

    /// Optimistically (`0ms`) flips Play/Pause state in UI and dispatches to GSMTC (with `300ms`
    /// delayed hardware recalibration inside `OsServicesHub`).
    pub fn media_toggle_play_pause(&self) {
        let optimistic_playing = {
            let mut media = self
                .last_media_playback
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if media.active {
                media.is_playing = !media.is_playing;
                Some(media.is_playing)
            } else {
                None
            }
        };
        if let Some(is_playing) = optimistic_playing
            && self.is_control_center_open()
        {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.media_is_playing != is_playing
                {
                    cc.media_is_playing = is_playing;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_toggle_play_pause();
        } else {
            crate::os_services::toggle_play_pause();
        }
    }

    /// Asynchronously skips to the next track on the active GSMTC session via `OsServicesHub`.
    pub fn media_skip_next(&self) {
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_skip_next();
        } else {
            crate::os_services::skip_next();
        }
    }

    /// Asynchronously skips to the previous track on the active GSMTC session via `OsServicesHub`.
    pub fn media_skip_previous(&self) {
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_skip_previous();
        } else {
            crate::os_services::skip_previous();
        }
    }


    /// Snapshot of `(optimistic_volume, volume_user_override_until)` for diagnostics & tests.
    #[allow(dead_code)]
    pub fn volume_override_snapshot(&self) -> VolumeOverrideTracker {
        self.volume_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Formats the concise localized hover focus-tooltip summary shown beneath the top MenuBar
/// network icon (`menubar-network`), reflecting independent Wired (Ethernet) & Wireless (WLAN)
/// link states with human-readable copy.
pub fn format_menubar_network_tooltip(
    locale: UiLocale,
    net: &crate::os_services::NetworkStatusSnapshot,
    eth: &crate::os_services::EthernetStatusSnapshot,
) -> String {
    let wifi_ssid = net
        .ssid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let eth_speed = eth
        .primary_speed_bps
        .and_then(crate::os_services::format_link_speed_compact)
        .or_else(|| {
            eth.adapters
                .iter()
                .find(|a| a.connected)
                .and_then(|a| a.format_compact_speed())
        });
    let no_internet = matches!(
        net.link_state,
        crate::os_services::NetworkLinkState::NoInternet(_)
    );

    match locale {
        UiLocale::ZhCn => match (net.wifi_connected, eth.any_connected) {
            (true, true) => {
                let ssid = wifi_ssid.unwrap_or("已连接");
                if let Some(sp) = eth_speed {
                    format!("无线：{ssid} · 有线 {sp}")
                } else {
                    format!("无线：{ssid} · 有线已连接")
                }
            }
            (true, false) => {
                let ssid = wifi_ssid.unwrap_or("已连接");
                if no_internet {
                    format!("无线网络：{ssid}（无互联网）")
                } else {
                    format!("无线网络：{ssid}")
                }
            }
            (false, true) => {
                if let Some(sp) = eth_speed {
                    format!("有线网络：已连接 · {sp}")
                } else {
                    "有线网络：已连接".to_string()
                }
            }
            (false, false) => {
                if net.has_wifi_adapter && !net.wifi_radio_on {
                    "网络：未连接（无线已关闭）".to_string()
                } else {
                    "网络：未连接".to_string()
                }
            }
        },
        UiLocale::EnUs => match (net.wifi_connected, eth.any_connected) {
            (true, true) => {
                let ssid = wifi_ssid.unwrap_or("Connected");
                if let Some(sp) = eth_speed {
                    format!("Wi-Fi: {ssid} · Wired {sp}")
                } else {
                    format!("Wi-Fi: {ssid} · Wired")
                }
            }
            (true, false) => {
                let ssid = wifi_ssid.unwrap_or("Connected");
                if no_internet {
                    format!("Wi-Fi: {ssid} (No Internet)")
                } else {
                    format!("Wi-Fi: {ssid}")
                }
            }
            (false, true) => {
                if let Some(sp) = eth_speed {
                    format!("Wired: Connected · {sp}")
                } else {
                    "Wired: Connected".to_string()
                }
            }
            (false, false) => {
                if net.has_wifi_adapter && !net.wifi_radio_on {
                    "Network: Not Connected (Wi-Fi Off)".to_string()
                } else {
                    "Network: Not Connected".to_string()
                }
            }
        },
    }
}

