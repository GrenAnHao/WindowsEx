//! Independent per-widget settings orchestration, live IP geolocation, and Open-Meteo city search.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use shell_ui::{PopoverContent, UiLocale, WidgetSettingsAction, WidgetSettingsCityItem, WidgetSettingsState, WIDGET_SETTINGS_WIDTH_DIP};
use shell_widget_ir::{KeyedWidgetNode, WidgetNode, WidgetSize};
use shell_widgets::{WidgetCommand, WidgetLocale, detect_current_location_for_locale, localize_city_name, search_weather_cities_for_locale, timezone_city_coords};

use crate::popovers::{ActivePopoverSource, PopoverController};
use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, localized_widget_display_name};
use super::layout_store::resolve_monitor_id_for_card_key;
use super::popover_routing::show_popover_content_on_monitor;

pub(super) fn desktop_card_supported_sizes(raw: Vec<WidgetSize>, fallback: WidgetSize) -> Vec<WidgetSize> {
    let f: Vec<WidgetSize> = raw.into_iter().filter(|sz| !sz.is_accessory()).collect();
    if f.is_empty() { vec![fallback] } else { f }
}

fn extract_notepad_text(node: &KeyedWidgetNode) -> Option<&str> {
    match &node.node {
        WidgetNode::NotePad { text, .. } => Some(text.as_str()),
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter().find_map(extract_notepad_text),
        WidgetNode::CardSection { child, .. } => extract_notepad_text(child),
        _ => None,
    }
}

fn make_settings_state(
    (card_id, instance_id): (Option<u64>, u64), widget_id: &str, view_name: Option<&str>,
    current_size: WidgetSize, supported_sizes: Vec<WidgetSize>, settings: BTreeMap<String, String>, locale: UiLocale,
) -> WidgetSettingsState {
    WidgetSettingsState {
        card_id, instance_id, widget_id: widget_id.into(),
        display_name: localized_widget_display_name(widget_id, view_name, locale),
        current_size, supported_sizes, settings,
        weather_detecting: false, weather_searching: false, weather_status_hint: None, weather_search_results: Vec::new(), locale,
    }
}

fn write_weather_cfg(cfg: &mut BTreeMap<String, String>, mode: &str, city: &str, lat: &str, lon: &str) {
    cfg.insert("location_mode".into(), mode.into()); cfg.insert("city".into(), city.into());
    cfg.insert("lat".into(), lat.into()); cfg.insert("lon".into(), lon.into());
}

impl DesktopWidgetsController {
    fn template_supported_sizes(&self, widget_id: &str, locale: UiLocale, fallback: WidgetSize) -> Vec<WidgetSize> {
        let raw = self.collect_templates(locale).into_iter().find(|t| t.widget_id == widget_id).map(|t| t.supported_sizes).unwrap_or_default();
        desktop_card_supported_sizes(raw, fallback)
    }

    fn view_name_for(&self, card_id: Option<u64>, instance_id: u64) -> Option<&str> {
        if let Some(cid) = card_id {
            self.cards.iter().find(|c| c.card_id == cid).and_then(|c| c.entries.iter().find(|e| e.instance_id == instance_id)).map(|v| v.display_name.as_str())
        } else {
            self.accessory_items.iter().find(|a| a.instance_id == instance_id).map(|v| v.display_name.as_str())
        }
    }

    pub fn build_settings_state_for_card(&self, card_id: u64, locale: UiLocale) -> Option<WidgetSettingsState> {
        let pcard = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        let item = pcard.effective_active_entry()?;
        let sizes = self.supported_desktop_sizes_for_card(card_id).unwrap_or_else(|| self.template_supported_sizes(&item.widget_id, locale, pcard.size));
        Some(make_settings_state((Some(card_id), item.instance_id), &item.widget_id, self.view_name_for(Some(card_id), item.instance_id), pcard.size, sizes, item.settings.clone(), locale))
    }

    pub fn build_settings_state_for_instance(&self, instance_id: u64, locale: UiLocale) -> Option<WidgetSettingsState> {
        for pcard in &self.layout.cards {
            if let Some(item) = pcard.entries.iter().find(|e| e.instance_id == instance_id) {
                let sizes = self.template_supported_sizes(&item.widget_id, locale, pcard.size);
                return Some(make_settings_state((Some(pcard.card_id), instance_id), &item.widget_id, self.view_name_for(Some(pcard.card_id), instance_id), pcard.size, sizes, item.settings.clone(), locale));
            }
        }
        let acc = self.layout.accessory_slots.iter().find(|a| a.instance_id == instance_id)?;
        Some(make_settings_state((None, instance_id), &acc.widget_id, self.view_name_for(None, instance_id), acc.size, vec![acc.size], acc.settings.clone(), locale))
    }

    fn open_settings_sheet(&self, ws: Option<WidgetSettingsState>, monitor_id: Option<isize>, runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>) {
        let Some(ws) = ws else { return; };
        let (inst_id, anchor) = (ws.instance_id, self.centered_anchor_for_monitor(monitor_id, WIDGET_SETTINGS_WIDTH_DIP));
        show_popover_content_on_monitor(ActivePopoverSource::WidgetSettings(inst_id), anchor, monitor_id, PopoverContent::WidgetSettings(ws), runtime, popovers);
        if let Ok(pop) = popovers.lock() { pop.set_keyboard_focusable(true); }
    }

    pub fn open_widget_settings_for_card_on_monitor(&self, card_id: u64, monitor_id: Option<isize>, runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>) {
        self.open_settings_sheet(self.build_settings_state_for_card(card_id, runtime.locale()), monitor_id, runtime, popovers);
    }

    pub fn open_accessory_settings_on_monitor(&self, widget_id: &str, monitor_id: Option<isize>, runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>) {
        let ws = self.layout.accessory_slots.iter().find(|a| a.widget_id == widget_id).and_then(|s| self.build_settings_state_for_instance(s.instance_id, runtime.locale()));
        self.open_settings_sheet(ws, monitor_id, runtime, popovers);
    }

    pub fn apply_widget_settings_action(
        &mut self, controller_arc: &Arc<Mutex<DesktopWidgetsController>>, action: WidgetSettingsAction,
        runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>,
    ) {
        match action {
            WidgetSettingsAction::SetOption { instance_id, key, value } => {
                if key == "location_mode" && value != "auto" { self.weather_loc_gen_for(instance_id).fetch_add(1, Ordering::AcqRel); }
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| { cfg.insert(key.clone(), value.clone()); });
                if key == "location_mode" && value == "auto" {
                    let loc_gen = self.weather_loc_gen_for(instance_id);
                    let next_gen = loc_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                    spawn_weather_location_detection(controller_arc, loc_gen, next_gen, instance_id, runtime);
                }
            }
            WidgetSettingsAction::SetCardSize { card_id, size } => {
                self.resize_card_in_place(card_id, size);
                if let Some(ws) = self.build_settings_state_for_card(card_id, runtime.locale()) {
                    runtime.popover_handle.update(move |st, _| if let PopoverContent::WidgetSettings(cur) = &mut st.content { cur.current_size = ws.current_size; });
                }
            }
            WidgetSettingsAction::SelectWeatherCity { instance_id, city, lat, lon } => {
                self.weather_loc_gen_for(instance_id).fetch_add(1, Ordering::AcqRel);
                self.weather_search_gen.fetch_add(1, Ordering::AcqRel);
                let (lat_s, lon_s) = (format!("{lat:.4}"), format!("{lon:.4}"));
                self.mutate_instance_settings(instance_id, |cfg| write_weather_cfg(cfg, "manual", &city, &lat_s, &lon_s));
                self.persist_layout();
                let hint = match runtime.locale() { UiLocale::ZhCn => format!("已设为 {city}"), UiLocale::ZhTw | UiLocale::ZhHk => format!("已設為 {city}"), UiLocale::EnUs => format!("Selected {city}") };
                runtime.popover_handle.update(move |st, _| {
                    if let PopoverContent::WidgetSettings(cur) = &mut st.content && cur.instance_id == instance_id {
                        cur.settings.insert("location_mode".into(), "manual".into()); cur.settings.insert("city".into(), city);
                        cur.weather_search_results.clear(); cur.weather_status_hint = Some(hint);
                    }
                });
            }
            WidgetSettingsAction::DetectWeatherLocation { instance_id } => {
                let loc_gen = self.weather_loc_gen_for(instance_id);
                let next_gen = loc_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                spawn_weather_location_detection(controller_arc, loc_gen, next_gen, instance_id, runtime);
            }
            WidgetSettingsAction::SearchWeatherCity { instance_id, query } => {
                let next_gen = self.weather_search_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                spawn_weather_city_search(Arc::clone(&self.weather_search_gen), next_gen, instance_id, query, runtime);
            }
            WidgetSettingsAction::AddReminderTask { instance_id, text } => {
                let loc = runtime.locale();
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
                    let mut list = read_tasks_list(cfg, loc);
                    if !text.trim().is_empty() && list.len() < 12 { list.push(text.trim().into()); }
                    cfg.insert("tasks_list".into(), list.join("\n"));
                });
            }
            WidgetSettingsAction::RemoveReminderTask { instance_id, index } => {
                let loc = runtime.locale();
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| {
                    let mut list = read_tasks_list(cfg, loc);
                    if index < list.len() { list.remove(index); }
                    cfg.insert("tasks_list".into(), list.join("\n"));
                });
            }
            WidgetSettingsAction::ClearNoteText { instance_id } => self.clear_widget_note_text(instance_id, Some(runtime)),
            WidgetSettingsAction::PickPhotoFolder { instance_id } => spawn_photo_folder_picker(controller_arc, instance_id, runtime, popovers),
            WidgetSettingsAction::SelectKnownPhotoDir { instance_id, kind } => if let Some(dir) = shell_win32::known_user_dir(&kind) {
                let s = dir.to_string_lossy().to_string();
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| { cfg.insert("photo_dir".into(), s.clone()); });
            },
            WidgetSettingsAction::ClearPhotoFolder { instance_id } => self.mutate_and_sync_setting(instance_id, runtime, |cfg| { cfg.remove("photo_dir"); }),
            WidgetSettingsAction::ResetDefaults { instance_id } => {
                self.mutate_and_sync_setting(instance_id, runtime, |cfg| cfg.clear());
                self.clear_mounted_note_edits(instance_id);
                runtime.popover_handle.update(move |st, _| {
                    if let PopoverContent::WidgetSettings(cur) = &mut st.content && cur.instance_id == instance_id {
                        cur.weather_search_results.clear(); cur.weather_status_hint = None;
                    }
                });
            }
            WidgetSettingsAction::Close => if let Ok(mut pop) = popovers.lock() { pop.close(runtime); },
        }
    }

    fn clear_mounted_note_edits(&self, instance_id: u64) {
        let clear = |handle: &rune::AppHandle<shell_ui::widget_renderer::DesktopWidgetsState>| {
            handle.update(move |st, tx| if let Some(ed) = st.note_edits.get_mut(&instance_id) {
                ed.clear(); ed.set_return_inserts_newline(true);
                st.note_edit_synced_text.insert(instance_id, String::new()); st.note_edit_pending_text.remove(&instance_id);
                let rev = st.note_edit_revs.entry(instance_id).or_insert(0); *rev = rev.wrapping_add(1);
                tx.wake_after(std::time::Duration::ZERO);
            });
        };
        if let Some(h) = &self.app_handle { clear(h); }
        for sec in self.secondary_surfaces.values() { clear(&sec.app_handle); }
    }

    pub fn set_widget_note_text(&mut self, instance_id: u64, text: String) {
        self.set_widget_note_text_for_slot(instance_id, "save_note", text, true);
    }

    pub fn set_widget_note_text_for_slot(&mut self, instance_id: u64, slot_id: &str, mut text: String, persist_now: bool) {
        if text.len() > 4096 {
            let mut end = 4096;
            while end > 0 && !text.is_char_boundary(end) { end -= 1; }
            text.truncate(end);
        }
        self.mutate_instance_settings(instance_id, |cfg| {
            cfg.insert("note_text".into(), text.clone());
            if !slot_id.is_empty() && slot_id != "save_note" && slot_id != "note_text" { cfg.insert(slot_id.into(), text.clone()); }
        });
        if persist_now { self.persist_layout(); } else { self.schedule_debounced_note_save(); }
    }

    pub fn clear_widget_note_text(&mut self, instance_id: u64, runtime: Option<&ShellRuntime>) {
        self.set_widget_note_text(instance_id, String::new());
        self.clear_mounted_note_edits(instance_id);
        if let Some(rt) = runtime { self.sync_popover_settings_snapshot(instance_id, rt); }
    }

    pub fn copy_widget_note_text(&self, instance_id: u64) {
        let cfg_txt = self.find_instance_settings(instance_id).and_then(|cfg| cfg.get("note_text").map(String::as_str)).filter(|s| !s.is_empty());
        let view_txt = self.cards.iter().flat_map(|c| c.entries.iter()).chain(&self.accessory_items)
            .find(|e| e.instance_id == instance_id).and_then(|e| e.tree.as_deref()).and_then(|t| extract_notepad_text(&t.root)).filter(|s| !s.is_empty());
        if let Some(txt) = cfg_txt.or(view_txt) { let _ = shell_win32::copy_text_to_clipboard(txt); }
    }

    fn mutate_and_sync_setting<F: FnMut(&mut BTreeMap<String, String>)>(&mut self, instance_id: u64, runtime: &ShellRuntime, f: F) {
        self.mutate_instance_settings(instance_id, f);
        self.persist_layout();
        self.sync_popover_settings_snapshot(instance_id, runtime);
    }

    pub(crate) fn resize_card_in_place(&mut self, card_id: u64, sz: WidgetSize) {
        if sz.is_accessory() || !self.supported_desktop_sizes_for_card(card_id).is_some_and(|a| a.contains(&sz)) { return; }
        let target = self.monitor_target_for_id(Some(self.card_monitor_id(card_id).unwrap_or(self.primary_monitor_id)));
        let (displays, primary_id) = (self.active_displays(), self.primary_monitor_id);
        if let Some(p) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) { p.size = sz; }
        let mut rects: Vec<(u64, f32, f32, WidgetSize)> = self.layout.cards.iter()
            .filter(|c| resolve_monitor_id_for_card_key(c.monitor_key.as_deref(), &displays, primary_id) == Some(target.monitor_id))
            .map(|c| (c.card_id, c.x_dip, c.y_dip, c.size)).collect();
        shell_ui::widget_renderer::reflow_cards_after_resize(&mut rects, card_id, target.work_area_dip);
        for (cid, nx, ny, _) in rects { if let Some(p) = self.layout.cards.iter_mut().find(|c| c.card_id == cid) { (p.x_dip, p.y_dip) = (nx, ny); } }
        if let Some(card) = self.cards.iter().find(|c| c.card_id == card_id) && let Some(h) = &self.runtime_handle {
            for entry in &card.entries { h.send(WidgetCommand::Resize { instance_id: entry.instance_id, size: sz }); }
        }
        self.rebuild_views_from_layout(); self.persist_layout(); self.sync_ui_and_surface();
    }

    pub(super) fn supported_desktop_sizes_for_card(&self, card_id: u64) -> Option<Vec<WidgetSize>> {
        let card = self.layout.cards.iter().find(|c| c.card_id == card_id)?;
        let templates = self.collect_templates(self.locale);
        let for_wid = |wid: &str| desktop_card_supported_sizes(templates.iter().find(|t| t.widget_id == wid).map(|t| t.supported_sizes.clone()).unwrap_or_default(), card.size);
        let mut enabled = card.entries.iter().filter(|e| e.enabled);
        let first = enabled.next().or_else(|| card.effective_active_entry())?;
        let mut allowed = for_wid(&first.widget_id);
        for entry in enabled { let other = for_wid(&entry.widget_id); allowed.retain(|sz| other.contains(sz)); }
        Some(if allowed.is_empty() { vec![card.size] } else { allowed })
    }

    fn find_instance_settings(&self, instance_id: u64) -> Option<&BTreeMap<String, String>> {
        self.layout.cards.iter().flat_map(|c| c.entries.iter()).find(|e| e.instance_id == instance_id).map(|e| &e.settings)
            .or_else(|| self.layout.accessory_slots.iter().find(|a| a.instance_id == instance_id).map(|a| &a.settings))
    }

    fn mutate_instance_settings<F: FnMut(&mut BTreeMap<String, String>)>(&mut self, instance_id: u64, mut f: F) -> Option<BTreeMap<String, String>> {
        let mut updated = None;
        for item in self.layout.cards.iter_mut().flat_map(|c| c.entries.iter_mut()) {
            if item.instance_id == instance_id { f(&mut item.settings); updated = Some(item.settings.clone()); }
        }
        for acc in &mut self.layout.accessory_slots {
            if acc.instance_id == instance_id { f(&mut acc.settings); updated = Some(acc.settings.clone()); }
        }
        if let (Some(cfg), Some(h)) = (&updated, &self.runtime_handle) { h.send(WidgetCommand::UpdateSettings { instance_id, settings: cfg.clone() }); }
        updated
    }

    fn weather_loc_gen_for(&mut self, instance_id: u64) -> Arc<AtomicU64> {
        Arc::clone(self.weather_loc_gens.entry(instance_id).or_insert_with(|| Arc::new(AtomicU64::new(0))))
    }

    fn sync_popover_settings_snapshot(&self, instance_id: u64, runtime: &ShellRuntime) {
        if let Some(ws) = self.build_settings_state_for_instance(instance_id, runtime.locale()) {
            runtime.popover_handle.update(move |st, _| if let PopoverContent::WidgetSettings(cur) = &mut st.content && cur.instance_id == instance_id { cur.settings = ws.settings; });
        }
    }
}

fn spawn_weather_location_detection(
    controller_arc: &Arc<Mutex<DesktopWidgetsController>>, loc_gen: Arc<AtomicU64>, expected_gen: u64, instance_id: u64, runtime: &Arc<ShellRuntime>,
) {
    let (ctrl_weak, rt_bg, loc) = (Arc::downgrade(controller_arc), Arc::clone(runtime), runtime.locale());
    let wloc = WidgetLocale::from_tag(loc.code());
    let fallback_city = localize_city_name(shell_win32::local_timezone_city_label(), wloc);
    std::thread::spawn(move || {
        let ok_msg = match loc { UiLocale::ZhCn => "已通过网络自动识别当前位置", UiLocale::ZhTw | UiLocale::ZhHk => "已透過網路自動偵測目前位置", UiLocale::EnUs => "Location auto-detected via network" };
        let (mut cand, hint) = match detect_current_location_for_locale(&fallback_city, loc.code()) {
            Ok(c) => (c, Some(ok_msg.into())),
            Err(err_hint) => (timezone_city_coords(&fallback_city), Some(err_hint)),
        };
        cand.name = localize_city_name(&cand.name, wloc);
        if loc_gen.load(Ordering::Acquire) != expected_gen { return; }
        let (lat_s, lon_s) = (format!("{:.4}", cand.lat), format!("{:.4}", cand.lon));
        if let Some(arc) = ctrl_weak.upgrade() && let Ok(mut ctrl) = arc.lock() {
            if loc_gen.load(Ordering::Acquire) != expected_gen || ctrl.find_instance_settings(instance_id).and_then(|m| m.get("location_mode")).is_some_and(|m| m == "manual") { return; }
            ctrl.mutate_instance_settings(instance_id, |cfg| write_weather_cfg(cfg, "auto", &cand.name, &lat_s, &lon_s));
            ctrl.persist_layout();
        }
        rt_bg.popover_handle.update(move |st, _| {
            if loc_gen.load(Ordering::Acquire) == expected_gen && let PopoverContent::WidgetSettings(cur) = &mut st.content
                && cur.instance_id == instance_id && cur.settings.get("location_mode").map(String::as_str) != Some("manual")
            {
                cur.weather_detecting = false;
                write_weather_cfg(&mut cur.settings, "auto", &cand.name, &lat_s, &lon_s);
                cur.weather_status_hint = hint;
            }
        });
    });
}

fn spawn_weather_city_search(search_gen: Arc<AtomicU64>, expected_gen: u64, instance_id: u64, query: String, runtime: &Arc<ShellRuntime>) {
    let (rt_bg, loc) = (Arc::clone(runtime), runtime.locale());
    std::thread::spawn(move || {
        let res = search_weather_cities_for_locale(&query, loc.code());
        if search_gen.load(Ordering::Acquire) != expected_gen { return; }
        rt_bg.popover_handle.update(move |st, _| {
            if search_gen.load(Ordering::Acquire) == expected_gen && let PopoverContent::WidgetSettings(cur) = &mut st.content && cur.instance_id == instance_id {
                cur.weather_searching = false;
                match res {
                    Ok(list) if list.is_empty() => {
                        cur.weather_search_results.clear();
                        cur.weather_status_hint = Some(match loc { UiLocale::ZhCn => "未找到匹配城市，请尝试中英文名称", UiLocale::ZhTw | UiLocale::ZhHk => "找不到符合的城市，請嘗試中英文名稱", UiLocale::EnUs => "No matching city found. Try another name." }.into());
                    }
                    Ok(list) => {
                        cur.weather_search_results = list.into_iter().map(|c| {
                            let subtitle = [c.admin, c.country].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                            WidgetSettingsCityItem { name: c.name, subtitle, lat: c.lat, lon: c.lon }
                        }).collect();
                        cur.weather_status_hint = None;
                    }
                    Err(err) => cur.weather_status_hint = Some(err),
                }
            }
        });
    });
}

fn read_tasks_list(cfg: &BTreeMap<String, String>, locale: UiLocale) -> Vec<String> {
    let raw = cfg.get("tasks_list").map(String::as_str).unwrap_or("");
    if raw.trim().is_empty() {
        return match locale {
            UiLocale::ZhCn => ["整理今日工作清单", "回复重要团队消息", "下午项目同步会"],
            UiLocale::ZhTw | UiLocale::ZhHk => ["整理今日工作清單", "回覆重要團隊訊息", "下午專案同步會"],
            UiLocale::EnUs => ["Daily tasks", "Reply to team", "Project sync"],
        }.into_iter().map(str::to_string).collect();
    }
    raw.split('\n').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

fn spawn_photo_folder_picker(controller_arc: &Arc<Mutex<DesktopWidgetsController>>, instance_id: u64, runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>) {
    let (ctrl_weak, rt_bg, pop_bg) = (Arc::downgrade(controller_arc), Arc::clone(runtime), Arc::clone(popovers));
    let dialog_title = match runtime.locale() { UiLocale::ZhCn => "选择照片目录", UiLocale::ZhTw | UiLocale::ZhHk => "選擇照片目錄", UiLocale::EnUs => "Choose Photo Folder" };
    let _ = std::thread::Builder::new().name("photo-folder-picker".into()).spawn(move || {
        if let Ok(mut pop) = pop_bg.lock() { pop.set_dismiss_guard_override(true, &rt_bg); }
        if let Some(dir_path) = shell_win32::pick_folder_dialog(0, dialog_title) {
            let dir_str = dir_path.to_string_lossy().to_string();
            if let Some(arc) = ctrl_weak.upgrade() && let Ok(mut ctrl) = arc.lock() {
                ctrl.mutate_instance_settings(instance_id, |cfg| { cfg.insert("photo_dir".into(), dir_str.clone()); });
                ctrl.persist_layout(); ctrl.sync_popover_settings_snapshot(instance_id, &rt_bg);
            }
        }
        if let Ok(mut pop) = pop_bg.lock() { pop.set_dismiss_guard_override(false, &rt_bg); pop.resume_dismiss_guard_after_sheet(&rt_bg, &pop_bg); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::layout_store::{PersistedWidgetCard, PersistedWidgetItem};

    fn test_card(card_id: u64, y_dip: f32, size: WidgetSize, widget_id: &str, settings: BTreeMap<String, String>) -> PersistedWidgetCard {
        PersistedWidgetCard {
            card_id, x_dip: 24.0, y_dip, size, monitor_key: None, mode_override: None, smart_rotate_enabled: false, active_index: 0,
            entries: vec![PersistedWidgetItem { instance_id: card_id, widget_id: widget_id.into(), enabled: true, settings }],
        }
    }

    #[test]
    fn weather_settings_stay_isolated_across_multiple_instances() {
        let mut ctrl = DesktopWidgetsController::new(true, false, [0.0, 0.0, 1440.0, 900.0], (0, 0), 1.0, true, false);
        ctrl.layout.cards = vec![
            test_card(1001, 48.0, WidgetSize::Medium, "weather_air", BTreeMap::from([("city".into(), "上海".into()), ("unit".into(), "c".into())])),
            test_card(1002, 240.0, WidgetSize::Large, "weather_air", BTreeMap::from([("city".into(), "北京".into()), ("unit".into(), "c".into())])),
        ];
        ctrl.mutate_instance_settings(1002, |cfg| { cfg.insert("city".into(), "东京".into()); cfg.insert("unit".into(), "f".into()); });
        let (s1, s2) = (ctrl.find_instance_settings(1001).unwrap(), ctrl.find_instance_settings(1002).unwrap());
        assert_eq!((s1.get("city").map(String::as_str), s1.get("unit").map(String::as_str)), (Some("上海"), Some("c")));
        assert_eq!((s2.get("city").map(String::as_str), s2.get("unit").map(String::as_str)), (Some("东京"), Some("f")));
    }

    #[test]
    fn notes_scratchpad_text_stays_isolated_across_multiple_instances() {
        let mut ctrl = DesktopWidgetsController::new(true, false, [0.0, 0.0, 1440.0, 900.0], (0, 0), 1.0, true, false);
        ctrl.layout.cards = vec![
            test_card(2001, 48.0, WidgetSize::Medium, "notes_quick", BTreeMap::new()),
            test_card(2002, 240.0, WidgetSize::Medium, "notes_quick", BTreeMap::new()),
        ];
        ctrl.set_widget_note_text(2001, "第一张备忘\n周一完成测试".into());
        ctrl.set_widget_note_text(2002, "Second note".into());
        assert_eq!(ctrl.find_instance_settings(2001).and_then(|s| s.get("note_text")).map(String::as_str), Some("第一张备忘\n周一完成测试"));
        assert_eq!(ctrl.find_instance_settings(2002).and_then(|s| s.get("note_text")).map(String::as_str), Some("Second note"));
        ctrl.clear_widget_note_text(2001, None);
        assert_eq!(ctrl.find_instance_settings(2001).and_then(|s| s.get("note_text")).map(String::as_str), Some(""));
        assert_eq!(ctrl.find_instance_settings(2002).and_then(|s| s.get("note_text")).map(String::as_str), Some("Second note"));
    }
}
