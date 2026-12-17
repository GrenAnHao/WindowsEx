//! Per-widget independent settings sheet (`380 x 500 DIP`), featuring schema-driven
//! domain sections, live Weather auto-geolocation + global city search, and persistent config.

use std::collections::BTreeMap;

use rune::{Color, El, Key, KeyEvent, ScrollFade, ScrollSpec, Spring, TextStyle, Tx, col, el, row, text, text_input};
use shell_widget_ir::WidgetSize;

use crate::colors::{
    accent_blue_for, destructive_red_for, fg_muted, fg_primary, fg_secondary, popover_card_border,
    popover_card_fill_accessible, popover_hover_fill, popover_separator, widget_stack_editor_controls,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};

use super::model::{PopoverContent, PopoverState};
use super::widget_settings_panels::{render_card_size_group, render_domain_section};

/// Width (DIPs) of the independent Widget Settings popover panel.
pub const WIDGET_SETTINGS_WIDTH_DIP: f32 = 380.0;
/// Height (DIPs) of the independent Widget Settings popover panel.
pub const WIDGET_SETTINGS_HEIGHT_DIP: f32 = 500.0;

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSettingsCityItem { pub name: String, pub subtitle: String, pub lat: f64, pub lon: f64 }

#[derive(Clone, Debug, PartialEq)]
pub enum WidgetSettingsAction {
    SetOption { instance_id: u64, key: String, value: String },
    SetCardSize { card_id: u64, size: WidgetSize },
    DetectWeatherLocation { instance_id: u64 },
    SearchWeatherCity { instance_id: u64, query: String },
    SelectWeatherCity { instance_id: u64, city: String, lat: f64, lon: f64 },
    AddReminderTask { instance_id: u64, text: String },
    RemoveReminderTask { instance_id: u64, index: usize },
    ClearNoteText { instance_id: u64 },
    PickPhotoFolder { instance_id: u64 },
    SelectKnownPhotoDir { instance_id: u64, kind: String },
    ClearPhotoFolder { instance_id: u64 },
    ResetDefaults { instance_id: u64 },
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSettingsState {
    pub card_id: Option<u64>, pub instance_id: u64, pub widget_id: String, pub display_name: String,
    pub current_size: WidgetSize, pub supported_sizes: Vec<WidgetSize>, pub settings: BTreeMap<String, String>,
    pub weather_detecting: bool, pub weather_searching: bool, pub weather_status_hint: Option<String>,
    pub weather_search_results: Vec<WidgetSettingsCityItem>, pub locale: UiLocale,
}

pub(super) struct SettingsPalette {
    pub pri: Color, pub sec: Color, pub muted: Color, pub card_bg: Color, pub border: Color,
    pub hover_bg: Color, pub sep: Color, pub accent: Color, pub danger: Color, pub green: Color,
    pub knob: Color, pub locale: UiLocale,
}

pub(super) type LocStr = (&'static str, &'static str, &'static str);

pub(super) fn tr_loc(locale: UiLocale, cn: &'static str, tw: &'static str, en: &'static str) -> &'static str {
    match locale { UiLocale::ZhCn => cn, UiLocale::ZhTw | UiLocale::ZhHk => tw, UiLocale::EnUs => en }
}

pub(super) fn tr_tuple(locale: UiLocale, (cn, tw, en): LocStr) -> &'static str { tr_loc(locale, cn, tw, en) }

pub(super) fn localize_preset_city_display(raw: &str, locale: UiLocale) -> String {
    const TABLE: [LocStr; 9] = [
        ("上海", "上海", "Shanghai"), ("北京", "北京", "Beijing"), ("深圳", "深圳", "Shenzhen"),
        ("杭州", "杭州", "Hangzhou"), ("成都", "成都", "Chengdu"), ("东京", "東京", "Tokyo"),
        ("伦敦", "倫敦", "London"), ("纽约", "紐約", "New York"), ("京都", "京都", "Kyoto"),
    ];
    let t = raw.trim();
    for (cn, tw, en) in TABLE {
        if t.eq_ignore_ascii_case(en) || t == cn || t == tw { return tr_loc(locale, cn, tw, en).to_string(); }
    }
    raw.to_string()
}

pub(super) fn widget_settings_body(s: &PopoverState, ws: &WidgetSettingsState, dark: bool, reduce_transparency: bool) -> El {
    let strings = ws.locale.strings();
    let (green, _, knob) = widget_stack_editor_controls();
    let p = SettingsPalette {
        pri: fg_primary(dark), sec: fg_secondary(dark), muted: fg_muted(dark),
        card_bg: popover_card_fill_accessible(dark, reduce_transparency), border: popover_card_border(dark),
        hover_bg: popover_hover_fill(dark), sep: popover_separator(dark), accent: accent_blue_for(dark),
        danger: destructive_red_for(dark), green, knob, locale: ws.locale,
    };
    let inst_id = ws.instance_id;
    let header = row().w_full().items_center().gap(8.0)
        .child(col().grow(1.0).min_w(0.0).gap(1.0)
            .child(text(ws.display_name.clone()).font(TextStyle::new(15.0, 700.0)).color(p.pri).truncate())
            .child(text(strings.widget_settings_title).font(TextStyle::new(11.0, 500.0)).color(p.sec).truncate()))
        .child(row().key("wset-reset").role("button").label(strings.widget_settings_reset).h(26.0).px(10.0).center().radius(13.0)
            .fill(p.card_bg).hover(p.hover_bg).hit().on_press(move |st: &mut PopoverState| { emit_action(st, WidgetSettingsAction::ResetDefaults { instance_id: inst_id }); })
            .motion(Spring::NONE).child(text(strings.widget_settings_reset).font(TextStyle::new(11.0, 600.0)).color(p.sec)))
        .child(row().key("wset-done").role("button").label(strings.widget_settings_done).h(28.0).px(12.0).center().radius(14.0)
            .fill(p.accent).hover(p.accent).hit().on_press(|st: &mut PopoverState| { emit_action(st, WidgetSettingsAction::Close); if let Some(cb) = &st.callbacks.on_dismiss { cb(); } })
            .motion(Spring::NONE).child(text(strings.widget_settings_done).font(TextStyle::new(12.0, 650.0)).color(Color::WHITE)));

    let mut body = col().w_full().gap(10.0).child(render_domain_section(s, ws, &p));
    if let Some(card_id) = ws.card_id && ws.supported_sizes.iter().filter(|sz| matches!(sz, WidgetSize::Small | WidgetSize::Medium | WidgetSize::Large | WidgetSize::XLarge)).count() > 1 {
        body = body.child(render_card_size_group(card_id, ws, strings.widget_settings_size, &p));
    }
    col().key("popover-widget-settings").w_full().h_full().padding(CC_PAD_DIP).gap(CC_GAP_DIP)
        .child(header).child(el().w_full().h(1.0).fill(p.sep))
        .child(col().w_full().grow(1.0).scroll(ScrollSpec::default()).scroll_fade(ScrollFade::feather(14.0)).child(body))
}

#[derive(Clone, Copy)]
pub(super) enum TextActionKind { SearchWeatherCity, AddReminderTask, SavePhotoCaption, SavePhotoFolder, SaveNoteTitle }

pub(super) fn render_text_action_bar(key: &str, s: &PopoverState, placeholder: &str, btn_label: &str, inst_id: u64, kind: TextActionKind, p: &SettingsPalette) -> El {
    let uses_alt = matches!(kind, TextActionKind::SavePhotoFolder);
    let active_edit = if uses_alt { &s.widget_settings_edit_alt } else { &s.widget_settings_edit };
    let field = text_input(active_edit, TextStyle::new(12.0, 480.0)).key(format!("{key}-input")).label(placeholder)
        .single_line().grow(1.0).min_w(0.0).color(p.pri).caret(p.accent, p.accent.alpha(0.32)).placeholder(placeholder, p.muted)
        .on_edit(move |st: &mut PopoverState| if uses_alt { &mut st.widget_settings_edit_alt } else { &mut st.widget_settings_edit })
        .on_input_key(move |st: &mut PopoverState, ev: &KeyEvent, _tx: &mut Tx| {
            if ev.key == Key::Enter { submit_text_action(st, inst_id, kind); return true; }
            false
        });
    let input_box = row().key(format!("{key}-box")).grow(1.0).min_w(0.0).h(30.0).px(9.0).items_center().radius(8.0).fill(p.card_bg).border(1.0, p.border).child(field);
    let submit_btn = row().key(format!("{key}-btn")).role("button").label(btn_label).h(30.0).px(12.0).center().radius(8.0)
        .fill(p.accent).hover(p.accent).hit().on_press(move |st: &mut PopoverState| submit_text_action(st, inst_id, kind))
        .motion(Spring::NONE).child(text(btn_label).font(TextStyle::new(11.5, 640.0)).color(Color::WHITE));
    row().w_full().gap(6.0).items_center().child(input_box).child(submit_btn)
}

fn submit_text_action(st: &mut PopoverState, inst_id: u64, kind: TextActionKind) {
    let uses_alt = matches!(kind, TextActionKind::SavePhotoFolder);
    let txt = if uses_alt { st.widget_settings_edit_alt.text.trim().to_string() } else { st.widget_settings_edit.text.trim().to_string() };
    if txt.is_empty() { return; }
    let act = match kind {
        TextActionKind::SearchWeatherCity => WidgetSettingsAction::SearchWeatherCity { instance_id: inst_id, query: txt },
        TextActionKind::AddReminderTask => { st.widget_settings_edit.clear(); WidgetSettingsAction::AddReminderTask { instance_id: inst_id, text: txt } }
        TextActionKind::SavePhotoCaption => WidgetSettingsAction::SetOption { instance_id: inst_id, key: "caption".into(), value: txt },
        TextActionKind::SavePhotoFolder => WidgetSettingsAction::SetOption { instance_id: inst_id, key: "photo_dir".into(), value: txt },
        TextActionKind::SaveNoteTitle => { st.widget_settings_edit.clear(); WidgetSettingsAction::SetOption { instance_id: inst_id, key: "title".into(), value: txt } }
    };
    emit_action(st, act);
}

pub(super) fn pill_btn(key: &str, label: &str, h: f32, active: bool, grow: bool, p: &SettingsPalette, on_press: impl Fn(&mut PopoverState) + Send + Sync + 'static) -> El {
    let mut r = row().key(key).role("button").label(label).h(h).px(8.0).center().radius(if h <= 26.0 { 7.0 } else { 8.0 })
        .fill(if active { p.accent } else { p.card_bg }).hover(if active { p.accent } else { p.hover_bg })
        .hit().on_press(on_press).motion(Spring::NONE);
    if grow { r = r.grow(1.0).min_w(0.0); }
    r.child(text(label).font(TextStyle::new(if h <= 26.0 { 11.0 } else { 11.5 }, 620.0)).color(if active { Color::WHITE } else { p.pri }).truncate())
}

pub(super) fn option_chip_full(key: &str, label: &str, active: bool, inst_id: u64, opt_key: &str, opt_val: &str, p: &SettingsPalette) -> El {
    let (k, v) = (opt_key.to_string(), opt_val.to_string());
    pill_btn(key, label, 28.0, active, true, p, move |st| emit_action(st, WidgetSettingsAction::SetOption { instance_id: inst_id, key: k.clone(), value: v.clone() }))
}

pub(super) fn toggle_row(key: &str, label: &str, checked: bool, inst_id: u64, opt_key: &str, p: &SettingsPalette) -> El {
    let (k, next_val) = (opt_key.to_string(), if checked { "false" } else { "true" }.to_string());
    let switch = row().w(36.0).h(20.0).padding(2.0).radius(10.0).fill(if checked { p.green } else { p.muted.alpha(0.35) }).items_center()
        .child(if checked { el().grow(1.0) } else { el().w(0.0) }).child(el().size(16.0, 16.0).radius(8.0).fill(p.knob));
    row().key(key).role("switch").label(label).w_full().min_h(34.0).px(10.0).gap(8.0).items_center().radius(10.0)
        .fill(p.card_bg).border(1.0, p.border).hover(p.hover_bg).hit()
        .on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::SetOption { instance_id: inst_id, key: k.clone(), value: next_val.clone() }))
        .motion(Spring::NONE).child(text(label).font(TextStyle::new(12.0, 500.0)).color(p.pri).grow(1.0)).child(switch)
}

pub(crate) fn emit_action(st: &mut PopoverState, act: WidgetSettingsAction) {
    if matches!(&act, WidgetSettingsAction::ResetDefaults { .. }) {
        st.widget_settings_edit.clear();
        st.widget_settings_edit_alt.clear();
    }
    if let PopoverContent::WidgetSettings(ws) = &mut st.content {
        match &act {
            WidgetSettingsAction::SetOption { key, value, .. } => { ws.settings.insert(key.clone(), value.clone()); }
            WidgetSettingsAction::SelectWeatherCity { city, lat, lon, .. } => {
                ws.settings.insert("location_mode".into(), "manual".into());
                ws.settings.insert("city".into(), city.clone());
                ws.settings.insert("lat".into(), format!("{lat:.4}"));
                ws.settings.insert("lon".into(), format!("{lon:.4}"));
                ws.weather_search_results.clear();
                ws.weather_status_hint = Some(match ws.locale { UiLocale::ZhCn => format!("已切换到 {city}"), UiLocale::ZhTw | UiLocale::ZhHk => format!("已切換至 {city}"), UiLocale::EnUs => format!("Switched to {city}") });
            }
            WidgetSettingsAction::DetectWeatherLocation { .. } => {
                ws.weather_detecting = true;
                ws.weather_status_hint = Some(tr_loc(ws.locale, "正在自动识别当前位置…", "正在自動偵測目前位置…", "Detecting current location…").into());
            }
            WidgetSettingsAction::SearchWeatherCity { query, .. } => {
                ws.weather_searching = true;
                ws.weather_status_hint = Some(match ws.locale { UiLocale::ZhCn => format!("正在搜索「{query}」…"), UiLocale::ZhTw | UiLocale::ZhHk => format!("正在搜尋「{query}」…"), UiLocale::EnUs => format!("Searching \"{query}\"…") });
            }
            WidgetSettingsAction::ClearPhotoFolder { .. } => { ws.settings.remove("photo_dir"); }
            WidgetSettingsAction::SetCardSize { size, .. } => { ws.current_size = *size; }
            WidgetSettingsAction::ResetDefaults { .. } => { ws.settings.clear(); ws.weather_search_results.clear(); ws.weather_status_hint = None; }
            _ => {}
        }
    }
    if let Some(cb) = &st.callbacks.on_widget_settings_action { cb(act); }
}

pub(super) fn setting_or<'a>(ws: &'a WidgetSettingsState, key: &str, default: &'a str) -> &'a str {
    ws.settings.get(key).map(String::as_str).filter(|s| !s.is_empty()).unwrap_or(default)
}

pub(super) fn setting_bool(ws: &WidgetSettingsState, key: &str, default: bool) -> bool {
    ws.settings.get(key).and_then(|v| match v.trim().to_ascii_lowercase().as_str() { "1" | "true" | "yes" | "on" => Some(true), "0" | "false" | "no" | "off" => Some(false), _ => None }).unwrap_or(default)
}

pub(super) fn parse_tasks_from_settings(ws: &WidgetSettingsState) -> Vec<String> {
    let raw = ws.settings.get("tasks_list").map(String::as_str).unwrap_or("");
    if raw.trim().is_empty() {
        return vec![tr_loc(ws.locale, "整理今日工作清单", "整理今日工作清單", "Daily tasks").into(), tr_loc(ws.locale, "回复重要团队消息", "回覆重要團隊訊息", "Reply to team").into(), tr_loc(ws.locale, "下午项目同步会", "下午專案同步會", "Project sync").into()];
    }
    raw.split('\n').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}
