//! Independent per-widget settings orchestration, live IP geolocation, and Open-Meteo city search.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use shell_ui::{
    PopoverContent, UiLocale, WidgetSettingsAction, WidgetSettingsCityItem, WidgetSettingsState,
    WIDGET_SETTINGS_WIDTH_DIP,
};
use shell_widget_ir::WidgetSize;
use shell_widgets::{
    WidgetCommand, WidgetLocale, detect_current_location_for_locale, localize_city_name,
    search_weather_cities_for_locale, timezone_city_coords,
};

use crate::popovers::{ActivePopoverSource, PopoverController};
use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::layout_store::resolve_monitor_id_for_card_key;
use super::popover_routing::show_popover_content_on_monitor;

pub(super) fn desktop_card_supported_sizes(
    raw: Vec<WidgetSize>,
    fallback: WidgetSize,
) -> Vec<WidgetSize> {
    let filtered: Vec<WidgetSize> = raw
        .into_iter()
        .filter(|sz| {
            matches!(
                sz,
                WidgetSize::Small | WidgetSize::Medium | WidgetSize::Large | WidgetSize::XLarge
            )
        })
        .collect();
    if filtered.is_empty() {
        vec![fallback]
    } else {
        filtered
    }
}

impl DesktopWidgetsController {
    /// Builds [`WidgetSettingsState`] for desktop card `card_id`'s currently visible widget.
    pub fn build_settings_state_for_card(
        &self,
        card_id: u64,
        locale: UiLocale,
    ) -> Option<WidgetSettingsState> {
        let pcard = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        let active_idx = pcard.active_index % pcard.entries.len().max(1);
        let item = pcard.entries.get(active_idx)?;
        let view = self
            .cards
            .iter()
            .find(|c| c.card_id == card_id)
            .and_then(|c| c.entries.iter().find(|e| e.instance_id == item.instance_id));
        let view_name = view.map(|v| v.display_name.as_str());
        let display_name = super::controller::localized_widget_display_name(
            &item.widget_id,
            view_name,
            locale,
        );
        let supported_sizes = desktop_card_supported_sizes(
            self.collect_templates(locale)
                .into_iter()
                .find(|t| t.widget_id == item.widget_id)
                .map(|t| t.supported_sizes)
                .unwrap_or_default(),
            pcard.size,
        );
        Some(WidgetSettingsState {
            card_id: Some(card_id),
            instance_id: item.instance_id,
            widget_id: item.widget_id.clone(),
            display_name,
            current_size: pcard.size,
            supported_sizes,
            settings: item.settings.clone(),
            weather_detecting: false,
            weather_searching: false,
            weather_status_hint: None,
            weather_search_results: Vec::new(),
            locale,
        })
    }

    /// Builds [`WidgetSettingsState`] for any mounted widget (desktop or Notification Center slot).
    pub fn build_settings_state_for_instance(
        &self,
        instance_id: u64,
        locale: UiLocale,
    ) -> Option<WidgetSettingsState> {
        for pcard in &self.layout.cards {
            if let Some(item) = pcard.entries.iter().find(|e| e.instance_id == instance_id) {
                let view_name = self
                    .cards
                    .iter()
                    .find(|c| c.card_id == pcard.card_id)
                    .and_then(|c| c.entries.iter().find(|e| e.instance_id == instance_id))
                    .map(|v| v.display_name.as_str());
                let display_name = super::controller::localized_widget_display_name(
                    &item.widget_id,
                    view_name,
                    locale,
                );
                let supported_sizes = desktop_card_supported_sizes(
                    self.collect_templates(locale)
                        .into_iter()
                        .find(|t| t.widget_id == item.widget_id)
                        .map(|t| t.supported_sizes)
                        .unwrap_or_default(),
                    pcard.size,
                );
                return Some(WidgetSettingsState {
                    card_id: Some(pcard.card_id),
                    instance_id,
                    widget_id: item.widget_id.clone(),
                    display_name,
                    current_size: pcard.size,
                    supported_sizes,
                    settings: item.settings.clone(),
                    weather_detecting: false,
                    weather_searching: false,
                    weather_status_hint: None,
                    weather_search_results: Vec::new(),
                    locale,
                });
            }
        }
        if let Some(acc) = self
            .layout
            .accessory_slots
            .iter()
            .find(|a| a.instance_id == instance_id)
        {
            let view_name = self
                .accessory_items
                .iter()
                .find(|a| a.instance_id == instance_id)
                .map(|v| v.display_name.as_str());
            let display_name = super::controller::localized_widget_display_name(
                &acc.widget_id,
                view_name,
                locale,
            );
            return Some(WidgetSettingsState {
                card_id: None,
                instance_id,
                widget_id: acc.widget_id.clone(),
                display_name,
                current_size: acc.size,
                supported_sizes: vec![acc.size],
                settings: acc.settings.clone(),
                weather_detecting: false,
                weather_searching: false,
                weather_status_hint: None,
                weather_search_results: Vec::new(),
                locale,
            });
        }
        None
    }

    /// Opens the independent settings sheet for desktop card `card_id`.
    #[allow(dead_code)]
    pub fn open_widget_settings_for_card(
        &self,
        card_id: u64,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let mon_id = self.card_monitor_id(card_id);
        self.open_widget_settings_for_card_on_monitor(card_id, mon_id, runtime, popovers);
    }

    /// Opens the independent settings sheet for desktop card `card_id` on `monitor_id`.
    pub fn open_widget_settings_for_card_on_monitor(
        &self,
        card_id: u64,
        monitor_id: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let Some(ws) = self.build_settings_state_for_card(card_id, runtime.locale()) else {
            return;
        };
        let inst_id = ws.instance_id;
        let anchor = self.centered_anchor_for_monitor(monitor_id, WIDGET_SETTINGS_WIDTH_DIP);
        show_popover_content_on_monitor(
            ActivePopoverSource::WidgetSettings(inst_id),
            anchor,
            monitor_id,
            PopoverContent::WidgetSettings(ws),
            runtime,
            popovers,
        );
        if let Ok(pop) = popovers.lock() {
            pop.set_keyboard_focusable(true);
        }
    }

    /// Opens the independent settings sheet for Notification Center accessory `widget_id`.
    #[allow(dead_code)]
    pub fn open_accessory_settings(
        &self,
        widget_id: &str,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        self.open_accessory_settings_on_monitor(widget_id, None, runtime, popovers);
    }

    /// Opens the independent settings sheet for Notification Center accessory `widget_id` on `monitor_id`.
    pub fn open_accessory_settings_on_monitor(
        &self,
        widget_id: &str,
        monitor_id: Option<isize>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let Some(slot) = self
            .layout
            .accessory_slots
            .iter()
            .find(|a| a.widget_id == widget_id)
        else {
            return;
        };
        let Some(ws) = self.build_settings_state_for_instance(slot.instance_id, runtime.locale())
        else {
            return;
        };
        let anchor = self.centered_anchor_for_monitor(monitor_id, WIDGET_SETTINGS_WIDTH_DIP);
        show_popover_content_on_monitor(
            ActivePopoverSource::WidgetSettings(slot.instance_id),
            anchor,
            monitor_id,
            PopoverContent::WidgetSettings(ws),
            runtime,
            popovers,
        );
        if let Ok(pop) = popovers.lock() {
            pop.set_keyboard_focusable(true);
        }
    }

    /// Applies one [`WidgetSettingsAction`] emitted by the open `WidgetSettings` sheet.
    pub fn apply_widget_settings_action(
        &mut self,
        controller_arc: &Arc<Mutex<DesktopWidgetsController>>,
        action: WidgetSettingsAction,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        match action {
            WidgetSettingsAction::SetOption {
                instance_id,
                key,
                value,
            } => self.apply_set_option_action(controller_arc, instance_id, key, value, runtime),
            WidgetSettingsAction::SetCardSize { card_id, size } => {
                self.apply_set_card_size_action(card_id, size, runtime);
            }
            WidgetSettingsAction::SelectWeatherCity {
                instance_id,
                city,
                lat,
                lon,
            } => self.apply_select_weather_city_action(instance_id, city, lat, lon, runtime),
            WidgetSettingsAction::DetectWeatherLocation { instance_id } => {
                let loc_gen = self.weather_loc_gen_for(instance_id);
                let next_gen = loc_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                spawn_weather_location_detection(
                    controller_arc,
                    loc_gen,
                    next_gen,
                    instance_id,
                    runtime,
                );
            }
            WidgetSettingsAction::SearchWeatherCity { instance_id, query } => {
                let next_gen = self
                    .weather_search_gen
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                    .wrapping_add(1);
                spawn_weather_city_search(
                    Arc::clone(&self.weather_search_gen),
                    next_gen,
                    instance_id,
                    query,
                    runtime,
                );
            }
            WidgetSettingsAction::AddReminderTask { instance_id, text } => {
                self.apply_add_reminder_task(instance_id, &text, runtime);
            }
            WidgetSettingsAction::RemoveReminderTask { instance_id, index } => {
                self.apply_remove_reminder_task(instance_id, index, runtime);
            }
            WidgetSettingsAction::ClearNoteText { instance_id } => {
                self.clear_widget_note_text(instance_id, Some(runtime));
            }
            WidgetSettingsAction::PickPhotoFolder { instance_id } => {
                spawn_photo_folder_picker(controller_arc, instance_id, runtime, popovers);
            }
            WidgetSettingsAction::SelectKnownPhotoDir { instance_id, kind } => {
                if let Some(dir) = shell_win32::known_user_dir(&kind) {
                    let dir_s = dir.to_string_lossy().to_string();
                    self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
                        cfg.insert("photo_dir".to_string(), dir_s.clone());
                    });
                }
            }
            WidgetSettingsAction::ClearPhotoFolder { instance_id } => {
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
                    cfg.remove("photo_dir");
                });
            }
            WidgetSettingsAction::ResetDefaults { instance_id } => {
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| cfg.clear());
            }
            WidgetSettingsAction::Close => {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
            }
        }
    }

    fn apply_set_option_action(
        &mut self,
        controller_arc: &Arc<Mutex<DesktopWidgetsController>>,
        instance_id: u64,
        key: String,
        value: String,
        runtime: &Arc<ShellRuntime>,
    ) {
        if key == "location_mode" && value != "auto" {
            self.weather_loc_gen_for(instance_id)
                .fetch_add(1, Ordering::AcqRel);
        }
        self.mutate_instance_settings(instance_id, |cfg| {
            cfg.insert(key.clone(), value.clone());
        });
        self.persist_layout();
        self.sync_popover_settings_snapshot(instance_id, runtime);
        if key == "location_mode" && value == "auto" {
            let loc_gen = self.weather_loc_gen_for(instance_id);
            let next_gen = loc_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            spawn_weather_location_detection(
                controller_arc,
                loc_gen,
                next_gen,
                instance_id,
                runtime,
            );
        }
    }

    fn apply_set_card_size_action(&mut self, card_id: u64, size: WidgetSize, runtime: &ShellRuntime) {
        self.resize_card_in_place(card_id, size);
        if let Some(ws) = self.build_settings_state_for_card(card_id, runtime.locale()) {
            runtime.popover_handle.update(move |st, _| {
                if let PopoverContent::WidgetSettings(cur) = &mut st.content {
                    cur.current_size = ws.current_size;
                }
            });
        }
    }

    fn apply_select_weather_city_action(
        &mut self,
        instance_id: u64,
        city: String,
        lat: f64,
        lon: f64,
        runtime: &ShellRuntime,
    ) {
        self.weather_loc_gen_for(instance_id)
            .fetch_add(1, Ordering::AcqRel);
        self.weather_search_gen.fetch_add(1, Ordering::AcqRel);
        let lat_s = format!("{lat:.4}");
        let lon_s = format!("{lon:.4}");
        let updates = [
            ("location_mode".to_string(), "manual".to_string()),
            ("city".to_string(), city.clone()),
            ("lat".to_string(), lat_s),
            ("lon".to_string(), lon_s),
        ];
        self.mutate_instance_settings(instance_id, |cfg| {
            for (k, v) in &updates {
                cfg.insert(k.clone(), v.clone());
            }
        });
        self.persist_layout();
        let selected_hint = match runtime.locale() {
            UiLocale::ZhCn => format!("已设为 {city}"),
            UiLocale::ZhTw | UiLocale::ZhHk => format!("已設為 {city}"),
            UiLocale::EnUs => format!("Selected {city}"),
        };
        runtime.popover_handle.update(move |st, _| {
            if let PopoverContent::WidgetSettings(cur) = &mut st.content
                && cur.instance_id == instance_id
            {
                cur.settings
                    .insert("location_mode".to_string(), "manual".to_string());
                cur.settings.insert("city".to_string(), city.clone());
                cur.weather_search_results.clear();
                cur.weather_status_hint = Some(selected_hint);
            }
        });
    }

    fn apply_add_reminder_task(&mut self, instance_id: u64, text: &str, runtime: &ShellRuntime) {
        let loc = runtime.locale();
        self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
            let mut list = read_tasks_list(cfg, loc);
            if !text.trim().is_empty() && list.len() < 12 {
                list.push(text.trim().to_string());
            }
            cfg.insert("tasks_list".to_string(), list.join("\n"));
        });
    }

    fn apply_remove_reminder_task(
        &mut self,
        instance_id: u64,
        index: usize,
        runtime: &ShellRuntime,
    ) {
        let loc = runtime.locale();
        self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
            let mut list = read_tasks_list(cfg, loc);
            if index < list.len() {
                list.remove(index);
            }
            cfg.insert("tasks_list".to_string(), list.join("\n"));
        });
    }

    /// Updates an inline `notes_quick` scratchpad's persisted text (`settings["note_text"]`)
    /// strictly for `instance_id` without overwriting other mounted note instances.
    pub fn set_widget_note_text(&mut self, instance_id: u64, mut text: String) {
        if text.len() > 4096 {
            let mut end = 4096;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        self.mutate_instance_settings(instance_id, |cfg| {
            cfg.insert("note_text".to_string(), text.clone());
        });
        self.persist_layout();
    }

    /// Clears `instance_id`'s scratchpad text both in settings and live `DesktopWidgetsState`.
    pub fn clear_widget_note_text(&mut self, instance_id: u64, runtime: Option<&ShellRuntime>) {
        self.set_widget_note_text(instance_id, String::new());
        let clear_in_handle = |handle: &rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>| {
            handle.update(move |st, tx| {
                if let Some(ed) = st.note_edits.get_mut(&instance_id) {
                    ed.clear();
                    ed.set_return_inserts_newline(true);
                    st.note_edit_synced_text.insert(instance_id, String::new());
                    st.note_edit_pending_text.remove(&instance_id);
                    tx.wake_after(std::time::Duration::ZERO);
                }
            });
        };
        if let Some(h) = &self.app_handle {
            clear_in_handle(h);
        }
        for sec in self.secondary_surfaces.values() {
            clear_in_handle(&sec.app_handle);
        }
        if let Some(rt) = runtime {
            self.sync_popover_settings_snapshot(instance_id, rt);
        }
    }

    /// Copies `instance_id`'s current scratchpad note text to the Windows clipboard.
    pub fn copy_widget_note_text(&self, instance_id: u64) {
        if let Some(txt) = self
            .find_instance_settings(instance_id)
            .and_then(|cfg| cfg.get("note_text"))
            .filter(|s| !s.is_empty())
        {
            let _ = shell_win32::copy_text_to_clipboard(txt);
        }
    }

    fn mutate_and_sync_setting<F>(
        &mut self,
        instance_id: u64,
        runtime: &ShellRuntime,
        f: F,
    ) where
        F: FnMut(&mut BTreeMap<String, String>),
    {
        self.mutate_instance_settings(instance_id, f);
        self.persist_layout();
        self.sync_popover_settings_snapshot(instance_id, runtime);
    }

    pub(crate) fn resize_card_in_place(&mut self, card_id: u64, sz: WidgetSize) {
        if sz.is_accessory() {
            return;
        }
        let Some(allowed) = self.supported_desktop_sizes_for_card(card_id) else {
            return;
        };
        if !allowed.contains(&sz) {
            return;
        }
        let card_mon = self
            .card_monitor_id(card_id)
            .unwrap_or(self.primary_monitor_id);
        let target = self.monitor_target_for_id(Some(card_mon));
        let displays = self.active_displays();
        let primary_id = self.primary_monitor_id;
        if let Some(p) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
            p.size = sz;
        }
        let mut rects: Vec<(u64, f32, f32, WidgetSize)> = self
            .layout
            .cards
            .iter()
            .filter(|c| {
                resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id)
                    == Some(target.monitor_id)
            })
            .map(|c| (c.card_id, c.x_dip, c.y_dip, c.size))
            .collect();
        shell_ui::widget_renderer::reflow_cards_after_resize(
            &mut rects,
            card_id,
            target.work_area_dip,
        );
        for (cid, nx, ny, _) in rects {
            if let Some(p) = self.layout.cards.iter_mut().find(|c| c.card_id == cid) {
                p.x_dip = nx;
                p.y_dip = ny;
            }
        }
        if let Some(card) = self.cards.iter().find(|c| c.card_id == card_id)
            && let Some(h) = &self.runtime_handle
        {
            for entry in &card.entries {
                h.send(WidgetCommand::Resize {
                    instance_id: entry.instance_id,
                    size: sz,
                });
            }
        }
        self.rebuild_views_from_layout();
        self.persist_layout();
        self.sync_ui_and_surface();
    }

    pub(super) fn supported_desktop_sizes_for_card(&self, card_id: u64) -> Option<Vec<WidgetSize>> {
        let card = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        let active_idx = card.active_index % card.entries.len().max(1);
        let item = card.entries.get(active_idx)?;
        let raw = self
            .collect_templates(self.locale)
            .into_iter()
            .find(|t| t.widget_id == item.widget_id)
            .map(|t| t.supported_sizes)
            .unwrap_or_default();
        Some(desktop_card_supported_sizes(raw, card.size))
    }

    fn find_instance_settings(&self, instance_id: u64) -> Option<&BTreeMap<String, String>> {
        for card in &self.layout.cards {
            if let Some(item) = card.entries.iter().find(|e| e.instance_id == instance_id) {
                return Some(&item.settings);
            }
        }
        self.layout
            .accessory_slots
            .iter()
            .find(|a| a.instance_id == instance_id)
            .map(|a| &a.settings)
    }

    fn mutate_instance_settings<F>(&mut self, instance_id: u64, mut f: F) -> Option<BTreeMap<String, String>>
    where
        F: FnMut(&mut BTreeMap<String, String>),
    {
        let mut updated: Option<BTreeMap<String, String>> = None;
        for card in &mut self.layout.cards {
            if let Some(item) = card.entries.iter_mut().find(|e| e.instance_id == instance_id) {
                f(&mut item.settings);
                updated = Some(item.settings.clone());
            }
        }
        for acc in &mut self.layout.accessory_slots {
            if acc.instance_id == instance_id {
                f(&mut acc.settings);
                updated = Some(acc.settings.clone());
            }
        }
        if let (Some(cfg), Some(h)) = (&updated, &self.runtime_handle) {
            h.send(WidgetCommand::UpdateSettings {
                instance_id,
                settings: cfg.clone(),
            });
        }
        updated
    }

    fn weather_loc_gen_for(&mut self, instance_id: u64) -> Arc<AtomicU64> {
        Arc::clone(
            self.weather_loc_gens
                .entry(instance_id)
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        )
    }

    fn sync_popover_settings_snapshot(&self, instance_id: u64, runtime: &ShellRuntime) {
        if let Some(ws) = self.build_settings_state_for_instance(instance_id, runtime.locale()) {
            runtime.popover_handle.update(move |st, _| {
                if let PopoverContent::WidgetSettings(cur) = &mut st.content
                    && cur.instance_id == instance_id
                {
                    cur.settings = ws.settings;
                }
            });
        }
    }
}

fn spawn_weather_location_detection(
    controller_arc: &Arc<Mutex<DesktopWidgetsController>>,
    loc_gen: Arc<std::sync::atomic::AtomicU64>,
    expected_gen: u64,
    instance_id: u64,
    runtime: &Arc<ShellRuntime>,
) {
    let ctrl_weak = Arc::downgrade(controller_arc);
    let rt_bg = Arc::clone(runtime);
    let loc = runtime.locale();
    let wloc = WidgetLocale::from_tag(loc.code());
    let fallback_city = localize_city_name(shell_win32::local_timezone_city_label(), wloc);
    std::thread::spawn(move || {
        let detected_msg = match loc {
            UiLocale::ZhCn => "已通过网络自动识别当前位置",
            UiLocale::ZhTw | UiLocale::ZhHk => "已透過網路自動偵測目前位置",
            UiLocale::EnUs => "Location auto-detected via network",
        };
        let resolved = match detect_current_location_for_locale(&fallback_city, loc.code()) {
            Ok(mut c) => {
                c.name = localize_city_name(&c.name, wloc);
                (c, Some(detected_msg.to_string()))
            }
            Err(err_hint) => {
                let mut c = timezone_city_coords(&fallback_city);
                c.name = localize_city_name(&c.name, wloc);
                (c, Some(err_hint))
            }
        };
        if loc_gen.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
            return;
        }
        let (cand, hint) = resolved;
        let lat_s = format!("{:.4}", cand.lat);
        let lon_s = format!("{:.4}", cand.lon);
        let updates = [
            ("location_mode".to_string(), "auto".to_string()),
            ("city".to_string(), cand.name.clone()),
            ("lat".to_string(), lat_s.clone()),
            ("lon".to_string(), lon_s.clone()),
        ];
        if let Some(arc) = ctrl_weak.upgrade()
            && let Ok(mut ctrl) = arc.lock()
        {
            if loc_gen.load(Ordering::Acquire) != expected_gen {
                return;
            }
            let switched_manual = ctrl
                .find_instance_settings(instance_id)
                .and_then(|m| m.get("location_mode"))
                .is_some_and(|mode| mode == "manual");
            if switched_manual {
                return;
            }
            ctrl.mutate_instance_settings(instance_id, |cfg| {
                for (k, v) in &updates {
                    cfg.insert(k.clone(), v.clone());
                }
            });
            ctrl.persist_layout();
        }
        let loc_gen_ui = Arc::clone(&loc_gen);
        rt_bg.popover_handle.update(move |st, _| {
            if loc_gen_ui.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            if let PopoverContent::WidgetSettings(cur) = &mut st.content
                && cur.instance_id == instance_id
                && cur.settings.get("location_mode").map(String::as_str) != Some("manual")
            {
                cur.weather_detecting = false;
                cur.settings.insert("location_mode".to_string(), "auto".to_string());
                cur.settings.insert("city".to_string(), cand.name);
                cur.settings.insert("lat".to_string(), lat_s);
                cur.settings.insert("lon".to_string(), lon_s);
                cur.weather_status_hint = hint;
            }
        });
    });
}

fn spawn_weather_city_search(
    search_gen: Arc<std::sync::atomic::AtomicU64>,
    expected_gen: u64,
    instance_id: u64,
    query: String,
    runtime: &Arc<ShellRuntime>,
) {
    let rt_bg = Arc::clone(runtime);
    let loc = runtime.locale();
    std::thread::spawn(move || {
        let res = search_weather_cities_for_locale(&query, loc.code());
        if search_gen.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
            return;
        }
        rt_bg.popover_handle.update(move |st, _| {
            if search_gen.load(std::sync::atomic::Ordering::Acquire) != expected_gen {
                return;
            }
            if let PopoverContent::WidgetSettings(cur) = &mut st.content
                && cur.instance_id == instance_id
            {
                cur.weather_searching = false;
                match res {
                    Ok(list) if list.is_empty() => {
                        cur.weather_search_results.clear();
                        cur.weather_status_hint = Some(
                            match loc {
                                UiLocale::ZhCn => "未找到匹配城市，请尝试中英文名称",
                                UiLocale::ZhTw | UiLocale::ZhHk => "找不到符合的城市，請嘗試中英文名稱",
                                UiLocale::EnUs => "No matching city found. Try another name.",
                            }
                            .to_string(),
                        );
                    }
                    Ok(list) => {
                        cur.weather_search_results = list
                            .into_iter()
                            .map(|c| {
                                let subtitle = [c.admin, c.country]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                WidgetSettingsCityItem {
                                    name: c.name,
                                    subtitle,
                                    lat: c.lat,
                                    lon: c.lon,
                                }
                            })
                            .collect();
                        cur.weather_status_hint = None;
                    }
                    Err(err) => {
                        cur.weather_status_hint = Some(err);
                    }
                }
            }
        });
    });
}

fn read_tasks_list(cfg: &BTreeMap<String, String>, locale: UiLocale) -> Vec<String> {
    let raw = cfg.get("tasks_list").map(String::as_str).unwrap_or("");
    if raw.trim().is_empty() {
        return match locale {
            UiLocale::ZhCn => vec![
                "整理今日工作清单".to_string(),
                "回复重要团队消息".to_string(),
                "下午项目同步会".to_string(),
            ],
            UiLocale::ZhTw | UiLocale::ZhHk => vec![
                "整理今日工作清單".to_string(),
                "回覆重要團隊訊息".to_string(),
                "下午專案同步會".to_string(),
            ],
            UiLocale::EnUs => vec![
                "Daily tasks".to_string(),
                "Reply to team".to_string(),
                "Project sync".to_string(),
            ],
        };
    }
    raw.split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn spawn_photo_folder_picker(
    controller_arc: &Arc<Mutex<DesktopWidgetsController>>,
    instance_id: u64,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let ctrl_weak = Arc::downgrade(controller_arc);
    let rt_bg = Arc::clone(runtime);
    let pop_bg = Arc::clone(popovers);
    let dialog_title = match runtime.locale() {
        UiLocale::ZhCn => "选择照片目录",
        UiLocale::ZhTw | UiLocale::ZhHk => "選擇照片目錄",
        UiLocale::EnUs => "Choose Photo Folder",
    };
    let _ = std::thread::Builder::new()
        .name("photo-folder-picker".into())
        .spawn(move || {
            if let Ok(mut pop) = pop_bg.lock() {
                pop.set_dismiss_guard_override(true, &rt_bg);
            }
            let picked = shell_win32::pick_folder_dialog(0, dialog_title);
            if let Some(dir_path) = picked {
                let dir_str = dir_path.to_string_lossy().to_string();
                if let Some(arc) = ctrl_weak.upgrade()
                    && let Ok(mut ctrl) = arc.lock()
                {
                    ctrl.mutate_instance_settings(instance_id, |cfg| {
                        cfg.insert("photo_dir".to_string(), dir_str.clone());
                    });
                    ctrl.persist_layout();
                    ctrl.sync_popover_settings_snapshot(instance_id, &rt_bg);
                }
            }
            if let Ok(mut pop) = pop_bg.lock() {
                pop.set_dismiss_guard_override(false, &rt_bg);
                pop.resume_dismiss_guard_after_sheet(&rt_bg, &pop_bg);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::layout_store::{PersistedWidgetCard, PersistedWidgetItem};

    #[test]
    fn weather_settings_stay_isolated_across_multiple_instances() {
        let mut ctrl = DesktopWidgetsController::new(
            true,
            false,
            [0.0, 0.0, 1440.0, 900.0],
            (0, 0),
            1.0,
            true,
            false,
        );
        ctrl.layout.cards = vec![
            PersistedWidgetCard {
                card_id: 1001,
                x_dip: 24.0,
                y_dip: 48.0,
                size: WidgetSize::Medium,
                monitor_key: None,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 1001,
                    widget_id: "weather_air".to_string(),
                    enabled: true,
                    settings: BTreeMap::from([("city".into(), "上海".into()), ("unit".into(), "c".into())]),
                }],
            },
            PersistedWidgetCard {
                card_id: 1002,
                x_dip: 24.0,
                y_dip: 240.0,
                size: WidgetSize::Large,
                monitor_key: None,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 1002,
                    widget_id: "weather_air".to_string(),
                    enabled: true,
                    settings: BTreeMap::from([("city".into(), "北京".into()), ("unit".into(), "c".into())]),
                }],
            },
        ];

        ctrl.mutate_instance_settings(1002, |cfg| {
            cfg.insert("city".to_string(), "东京".to_string());
            cfg.insert("unit".to_string(), "f".to_string());
        });

        let s1 = ctrl.find_instance_settings(1001).unwrap();
        let s2 = ctrl.find_instance_settings(1002).unwrap();
        assert_eq!(s1.get("city").map(String::as_str), Some("上海"));
        assert_eq!(s1.get("unit").map(String::as_str), Some("c"));
        assert_eq!(s2.get("city").map(String::as_str), Some("东京"));
        assert_eq!(s2.get("unit").map(String::as_str), Some("f"));
    }

    #[test]
    fn notes_scratchpad_text_stays_isolated_across_multiple_instances() {
        let mut ctrl = DesktopWidgetsController::new(
            true,
            false,
            [0.0, 0.0, 1440.0, 900.0],
            (0, 0),
            1.0,
            true,
            false,
        );
        ctrl.layout.cards = vec![
            PersistedWidgetCard {
                card_id: 2001,
                x_dip: 24.0,
                y_dip: 48.0,
                size: WidgetSize::Medium,
                monitor_key: None,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 2001,
                    widget_id: "notes_quick".to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            },
            PersistedWidgetCard {
                card_id: 2002,
                x_dip: 24.0,
                y_dip: 240.0,
                size: WidgetSize::Medium,
                monitor_key: None,
                mode_override: None,
                smart_rotate_enabled: false,
                active_index: 0,
                entries: vec![PersistedWidgetItem {
                    instance_id: 2002,
                    widget_id: "notes_quick".to_string(),
                    enabled: true,
                    settings: BTreeMap::new(),
                }],
            },
        ];

        ctrl.set_widget_note_text(2001, "第一张备忘\n周一完成测试".to_string());
        ctrl.set_widget_note_text(2002, "Second note".to_string());
        assert_eq!(
            ctrl.find_instance_settings(2001).and_then(|s| s.get("note_text")).map(String::as_str),
            Some("第一张备忘\n周一完成测试")
        );
        assert_eq!(
            ctrl.find_instance_settings(2002).and_then(|s| s.get("note_text")).map(String::as_str),
            Some("Second note")
        );

        ctrl.clear_widget_note_text(2001, None);
        assert_eq!(
            ctrl.find_instance_settings(2001).and_then(|s| s.get("note_text")).map(String::as_str),
            Some("")
        );
        assert_eq!(
            ctrl.find_instance_settings(2002).and_then(|s| s.get("note_text")).map(String::as_str),
            Some("Second note")
        );
    }
}
