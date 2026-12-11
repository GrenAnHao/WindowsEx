//! Per-widget independent settings sheet (`380 x 500 DIP`), featuring live Weather
//! auto-geolocation + global city search, dial & timer customization, reminder editing,
//! card size switching, and persistent configuration storage.

use std::collections::BTreeMap;

use rune::{Color, El, Key, KeyEvent, ScrollFade, ScrollSpec, Spring, TextStyle, Tx, col, el, icon, row, text, text_input};
use shell_widget_ir::{SfSymbol, WidgetSize};

use crate::colors::{
    accent_blue_for, destructive_red_for, fg_muted, fg_primary, fg_secondary, popover_card_border,
    popover_card_fill_accessible, popover_hover_fill, popover_separator,
    widget_stack_editor_controls,
};
use crate::i18n::UiLocale;
use crate::tokens::{CC_GAP_DIP, CC_PAD_DIP};
use crate::widget_renderer::icon_for_sf_symbol;

use super::model::{PopoverContent, PopoverState};
use super::widget_settings_panels::{
    render_card_size_group, render_clock_section, render_other_widget_section,
    render_pomodoro_section, render_reminders_section, render_system_section,
    render_weather_presets_and_unit, render_weather_search_results,
};

/// Width (DIPs) of the independent Widget Settings popover panel.
pub const WIDGET_SETTINGS_WIDTH_DIP: f32 = 380.0;
/// Height (DIPs) of the independent Widget Settings popover panel.
pub const WIDGET_SETTINGS_HEIGHT_DIP: f32 = 500.0;

/// Searchable city candidate displayed inside the Weather Settings search list.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSettingsCityItem {
    pub name: String,
    pub subtitle: String,
    pub lat: f64,
    pub lon: f64,
}

/// Interactive mutation emitted by [`WidgetSettingsState`] back to `shell-app`.
#[derive(Clone, Debug, PartialEq)]
pub enum WidgetSettingsAction {
    SetOption {
        instance_id: u64,
        key: String,
        value: String,
    },
    SetCardSize {
        card_id: u64,
        size: WidgetSize,
    },
    DetectWeatherLocation {
        instance_id: u64,
    },
    SearchWeatherCity {
        instance_id: u64,
        query: String,
    },
    SelectWeatherCity {
        instance_id: u64,
        city: String,
        lat: f64,
        lon: f64,
    },
    AddReminderTask {
        instance_id: u64,
        text: String,
    },
    RemoveReminderTask {
        instance_id: u64,
        index: usize,
    },
    AddNoteItem {
        instance_id: u64,
        text: String,
    },
    RemoveNoteItem {
        instance_id: u64,
        index: usize,
    },
    PinNoteItem {
        instance_id: u64,
        index: usize,
    },
    PickPhotoFolder {
        instance_id: u64,
    },
    SelectKnownPhotoDir {
        instance_id: u64,
        kind: String,
    },
    ClearPhotoFolder {
        instance_id: u64,
    },
    ResetDefaults {
        instance_id: u64,
    },
    Close,
}

/// Interactive state rendered inside [`PopoverContent::WidgetSettings`].
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSettingsState {
    pub card_id: Option<u64>,
    pub instance_id: u64,
    pub widget_id: String,
    pub display_name: String,
    pub current_size: WidgetSize,
    pub supported_sizes: Vec<WidgetSize>,
    pub settings: BTreeMap<String, String>,
    pub weather_detecting: bool,
    pub weather_searching: bool,
    pub weather_status_hint: Option<String>,
    pub weather_search_results: Vec<WidgetSettingsCityItem>,
    pub locale: UiLocale,
}

pub(super) struct SettingsPalette {
    pub pri: Color,
    pub sec: Color,
    pub muted: Color,
    pub card_bg: Color,
    pub border: Color,
    pub hover_bg: Color,
    pub sep: Color,
    pub accent: Color,
    pub danger: Color,
    pub green: Color,
    pub knob: Color,
    pub locale: UiLocale,
}

pub(super) fn tr_loc(
    locale: UiLocale,
    cn: &'static str,
    tw: &'static str,
    en: &'static str,
) -> &'static str {
    match locale {
        UiLocale::ZhCn => cn,
        UiLocale::ZhTw | UiLocale::ZhHk => tw,
        UiLocale::EnUs => en,
    }
}

fn localize_preset_city_display(raw: &str, locale: UiLocale) -> String {
    const TABLE: [(&str, &str, &str); 9] = [
        ("上海", "上海", "Shanghai"),
        ("北京", "北京", "Beijing"),
        ("深圳", "深圳", "Shenzhen"),
        ("杭州", "杭州", "Hangzhou"),
        ("成都", "成都", "Chengdu"),
        ("东京", "東京", "Tokyo"),
        ("伦敦", "倫敦", "London"),
        ("纽约", "紐約", "New York"),
        ("京都", "京都", "Kyoto"),
    ];
    let t = raw.trim();
    for (cn, tw, en) in TABLE {
        if t.eq_ignore_ascii_case(en) || t == cn || t == tw {
            return tr_loc(locale, cn, tw, en).to_string();
        }
    }
    raw.to_string()
}

pub(super) fn widget_settings_body(
    s: &PopoverState,
    ws: &WidgetSettingsState,
    dark: bool,
    reduce_transparency: bool,
) -> El {
    let strings = ws.locale.strings();
    let (green, _, knob) = widget_stack_editor_controls();
    let p = SettingsPalette {
        pri: fg_primary(dark),
        sec: fg_secondary(dark),
        muted: fg_muted(dark),
        card_bg: popover_card_fill_accessible(dark, reduce_transparency),
        border: popover_card_border(dark),
        hover_bg: popover_hover_fill(dark),
        sep: popover_separator(dark),
        accent: accent_blue_for(dark),
        danger: destructive_red_for(dark),
        green,
        knob,
        locale: ws.locale,
    };

    let inst_id = ws.instance_id;
    let header = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(ws.display_name.clone())
                        .font(TextStyle::new(15.0, 700.0))
                        .color(p.pri)
                        .truncate(),
                )
                .child(
                    text(strings.widget_settings_title)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(p.sec)
                        .truncate(),
                ),
        )
        .child(
            row()
                .key("wset-reset")
                .role("button")
                .label(strings.widget_settings_reset)
                .h(26.0)
                .px(10.0)
                .center()
                .radius(13.0)
                .fill(p.card_bg)
                .hover(p.hover_bg)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::ResetDefaults { instance_id: inst_id });
                })
                .motion(Spring::NONE)
                .child(
                    text(strings.widget_settings_reset)
                        .font(TextStyle::new(11.0, 600.0))
                        .color(p.sec),
                ),
        )
        .child(
            row()
                .key("wset-done")
                .role("button")
                .label(strings.widget_settings_done)
                .h(28.0)
                .px(12.0)
                .center()
                .radius(14.0)
                .fill(p.accent)
                .hover(p.accent)
                .hit()
                .on_press(|st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::Close);
                    if let Some(cb) = &st.callbacks.on_dismiss {
                        cb();
                    }
                })
                .motion(Spring::NONE)
                .child(
                    text(strings.widget_settings_done)
                        .font(TextStyle::new(12.0, 650.0))
                        .color(Color::WHITE),
                ),
        );

    let specific = match ws.widget_id.as_str() {
        "weather_air" => render_weather_section(s, ws, &p),
        "clock_calendar" => render_clock_section(ws, &p),
        "system_pulse" => render_system_section(ws, &p),
        "focus_pomodoro" => render_pomodoro_section(ws, &p),
        "reminders_tasks" => render_reminders_section(s, ws, &p),
        _ => render_other_widget_section(s, ws, &p),
    };

    let mut body = col().w_full().gap(10.0).child(specific);
    if let Some(card_id) = ws.card_id
        && ws
            .supported_sizes
            .iter()
            .filter(|sz| {
                matches!(
                    sz,
                    WidgetSize::Small
                        | WidgetSize::Medium
                        | WidgetSize::Large
                        | WidgetSize::XLarge
                )
            })
            .count()
            > 1
    {
        body = body.child(render_card_size_group(card_id, ws, strings.widget_settings_size, &p));
    }

    col()
        .key("popover-widget-settings")
        .w_full()
        .h_full()
        .padding(CC_PAD_DIP)
        .gap(CC_GAP_DIP)
        .child(header)
        .child(el().w_full().h(1.0).fill(p.sep))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .scroll(ScrollSpec::default())
                .scroll_fade(ScrollFade::feather(14.0))
                .child(body),
        )
}

fn render_weather_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    let inst_id = ws.instance_id;
    let loc = p.locale;
    let loc_mode = setting_or(ws, "location_mode", "auto");
    let is_auto = loc_mode != "manual";
    let raw_city = setting_or(ws, "city", "上海");
    let city_lbl = localize_preset_city_display(raw_city, loc);
    let lat_lbl = setting_or(ws, "lat", "31.2304");
    let lon_lbl = setting_or(ws, "lon", "121.4737");
    let unit = setting_or(ws, "unit", "c");
    let show_details = setting_bool(ws, "show_details", true);

    let mode_row = row()
        .w_full()
        .gap(6.0)
        .child(option_chip_full("wset-w-auto", tr_loc(loc, "自动当前定位", "自動目前定位", "Auto Location"), is_auto, inst_id, "location_mode", "auto", p))
        .child(option_chip_full("wset-w-manual", tr_loc(loc, "手动设置城市", "手動設定城市", "Manual City"), !is_auto, inst_id, "location_mode", "manual", p));

    let cur_city_heading = if is_auto {
        match loc {
            UiLocale::ZhCn => format!("当前位置：{city_lbl}"),
            UiLocale::ZhTw | UiLocale::ZhHk => format!("目前位置：{city_lbl}"),
            UiLocale::EnUs => format!("Current: {city_lbl}"),
        }
    } else {
        match loc {
            UiLocale::ZhCn => format!("已选城市：{city_lbl}"),
            UiLocale::ZhTw | UiLocale::ZhHk => format!("已選城市：{city_lbl}"),
            UiLocale::EnUs => format!("Selected: {city_lbl}"),
        }
    };
    let coords_fallback = match loc {
        UiLocale::ZhCn => format!("坐标 {lat_lbl}, {lon_lbl}"),
        UiLocale::ZhTw | UiLocale::ZhHk => format!("座標 {lat_lbl}, {lon_lbl}"),
        UiLocale::EnUs => format!("Coords {lat_lbl}, {lon_lbl}"),
    };
    let relocate_lbl = if ws.weather_detecting {
        tr_loc(loc, "定位中…", "定位中…", "Locating…")
    } else {
        tr_loc(loc, "重新定位", "重新定位", "Relocate")
    };

    let cur_loc_card = row()
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .items_center()
        .radius(10.0)
        .fill(p.card_bg)
        .border(1.0, p.border)
        .child(icon(icon_for_sf_symbol(SfSymbol::MapPin), 16.0).color(p.accent))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(cur_city_heading)
                    .font(TextStyle::new(12.5, 650.0))
                    .color(p.pri)
                    .truncate(),
                )
                .child(
                    text(ws.weather_status_hint.clone().unwrap_or(coords_fallback))
                    .font(TextStyle::new(10.8, 450.0))
                    .color(p.sec)
                    .truncate(),
                ),
        )
        .child(
            row()
                .key("wset-w-detect")
                .role("button")
                .label(tr_loc(loc, "重新定位", "重新定位", "Relocate"))
                .h(26.0)
                .px(10.0)
                .gap(4.0)
                .center()
                .radius(13.0)
                .fill(p.accent.alpha(0.16))
                .hover(p.accent.alpha(0.26))
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::DetectWeatherLocation { instance_id: inst_id });
                })
                .motion(Spring::NONE)
                .child(icon(icon_for_sf_symbol(SfSymbol::Refresh), 11.0).color(p.accent))
                .child(
                    text(relocate_lbl)
                        .font(TextStyle::new(11.0, 620.0))
                        .color(p.accent),
                ),
        );

    let search_bar = render_text_action_bar(
        "wset-w-search",
        s,
        tr_loc(loc, "输入城市名（如 北京 / Tokyo / London）", "輸入城市名（如 台北 / Tokyo / London）", "Search city (e.g. Tokyo / London)"),
        if ws.weather_searching {
            tr_loc(loc, "搜索中", "搜尋中", "Searching")
        } else {
            tr_loc(loc, "搜索", "搜尋", "Search")
        },
        inst_id,
        TextActionKind::SearchWeatherCity,
        p,
    );

    let mut loc_col = col()
        .w_full()
        .gap(8.0)
        .child(mode_row)
        .child(cur_loc_card)
        .child(search_bar);

    if !ws.weather_search_results.is_empty() {
        loc_col = loc_col.child(render_weather_search_results(
            inst_id,
            &ws.weather_search_results,
            p,
        ));
    }

    loc_col.child(render_weather_presets_and_unit(
        inst_id,
        is_auto,
        &city_lbl,
        unit,
        show_details,
        p,
    ))
}

#[derive(Clone, Copy)]
pub(super) enum TextActionKind {
    SearchWeatherCity,
    AddReminderTask,
    SavePhotoCaption,
    SavePhotoFolder,
    AddNoteItem,
}

pub(super) fn render_text_action_bar(
    key: &str,
    s: &PopoverState,
    placeholder: &str,
    btn_label: &str,
    inst_id: u64,
    kind: TextActionKind,
    p: &SettingsPalette,
) -> El {
    let uses_alt = matches!(kind, TextActionKind::SavePhotoFolder);
    let active_edit = if uses_alt {
        &s.widget_settings_edit_alt
    } else {
        &s.widget_settings_edit
    };
    let field = text_input(active_edit, TextStyle::new(12.0, 480.0))
        .key(format!("{key}-input"))
        .label(placeholder)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.pri)
        .caret(p.accent, p.accent.alpha(0.32))
        .placeholder(placeholder, p.muted)
        .on_edit(move |st: &mut PopoverState| {
            if uses_alt {
                &mut st.widget_settings_edit_alt
            } else {
                &mut st.widget_settings_edit
            }
        })
        .on_input_key(move |st: &mut PopoverState, ev: &KeyEvent, _tx: &mut Tx| {
            if ev.key == Key::Enter {
                submit_text_action(st, inst_id, kind);
                return true;
            }
            false
        });

    let input_box = row()
        .key(format!("{key}-box"))
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(9.0)
        .items_center()
        .radius(8.0)
        .fill(p.card_bg)
        .border(1.0, p.border)
        .child(field);

    let submit_btn = row()
        .key(format!("{key}-btn"))
        .role("button")
        .label(btn_label)
        .h(30.0)
        .px(12.0)
        .center()
        .radius(8.0)
        .fill(p.accent)
        .hover(p.accent)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            submit_text_action(st, inst_id, kind);
        })
        .motion(Spring::NONE)
        .child(
            text(btn_label)
                .font(TextStyle::new(11.5, 640.0))
                .color(Color::WHITE),
        );

    row().w_full().gap(6.0).items_center().child(input_box).child(submit_btn)
}

fn submit_text_action(st: &mut PopoverState, inst_id: u64, kind: TextActionKind) {
    let uses_alt = matches!(kind, TextActionKind::SavePhotoFolder);
    let txt = if uses_alt {
        st.widget_settings_edit_alt.text.trim().to_string()
    } else {
        st.widget_settings_edit.text.trim().to_string()
    };
    if txt.is_empty() {
        return;
    }
    let act = match kind {
        TextActionKind::SearchWeatherCity => WidgetSettingsAction::SearchWeatherCity {
            instance_id: inst_id,
            query: txt,
        },
        TextActionKind::AddReminderTask => {
            st.widget_settings_edit.clear();
            WidgetSettingsAction::AddReminderTask {
                instance_id: inst_id,
                text: txt,
            }
        }
        TextActionKind::SavePhotoCaption => WidgetSettingsAction::SetOption {
            instance_id: inst_id,
            key: "caption".to_string(),
            value: txt,
        },
        TextActionKind::SavePhotoFolder => WidgetSettingsAction::SetOption {
            instance_id: inst_id,
            key: "photo_dir".to_string(),
            value: txt,
        },
        TextActionKind::AddNoteItem => {
            st.widget_settings_edit.clear();
            WidgetSettingsAction::AddNoteItem {
                instance_id: inst_id,
                text: txt,
            }
        }
    };
    emit_action(st, act);
}

pub(super) fn option_chip_full(
    key: &str,
    label: &str,
    active: bool,
    inst_id: u64,
    opt_key: &str,
    opt_val: &str,
    p: &SettingsPalette,
) -> El {
    let k = opt_key.to_string();
    let v = opt_val.to_string();
    row()
        .key(key)
        .role("button")
        .label(label)
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .px(8.0)
        .center()
        .radius(8.0)
        .fill(if active { p.accent } else { p.card_bg })
        .hover(if active { p.accent } else { p.hover_bg })
        .hit()
        .on_press(move |st: &mut PopoverState| {
            emit_action(
                st,
                WidgetSettingsAction::SetOption {
                    instance_id: inst_id,
                    key: k.clone(),
                    value: v.clone(),
                },
            );
        })
        .motion(Spring::NONE)
        .child(
            text(label)
                .font(TextStyle::new(11.5, 620.0))
                .color(if active { Color::WHITE } else { p.pri })
                .truncate(),
        )
}

pub(super) fn toggle_row(
    key: &str,
    label: &str,
    checked: bool,
    inst_id: u64,
    opt_key: &str,
    p: &SettingsPalette,
) -> El {
    let k = opt_key.to_string();
    let next_val = if checked { "false" } else { "true" }.to_string();
    let switch = row()
        .w(36.0)
        .h(20.0)
        .padding(2.0)
        .radius(10.0)
        .fill(if checked { p.green } else { p.muted.alpha(0.35) })
        .items_center()
        .child(if checked { el().grow(1.0) } else { el().w(0.0) })
        .child(el().size(16.0, 16.0).radius(8.0).fill(p.knob));

    row()
        .key(key)
        .role("switch")
        .label(label)
        .w_full()
        .min_h(34.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(10.0)
        .fill(p.card_bg)
        .border(1.0, p.border)
        .hover(p.hover_bg)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            emit_action(
                st,
                WidgetSettingsAction::SetOption {
                    instance_id: inst_id,
                    key: k.clone(),
                    value: next_val.clone(),
                },
            );
        })
        .motion(Spring::NONE)
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(p.pri).grow(1.0))
        .child(switch)
}

pub(crate) fn emit_action(st: &mut PopoverState, act: WidgetSettingsAction) {
    if let PopoverContent::WidgetSettings(ws) = &mut st.content {
        match &act {
            WidgetSettingsAction::SetOption { key, value, .. } => {
                ws.settings.insert(key.clone(), value.clone());
            }
            WidgetSettingsAction::SelectWeatherCity { city, lat, lon, .. } => {
                ws.settings.insert("location_mode".to_string(), "manual".to_string());
                ws.settings.insert("city".to_string(), city.clone());
                ws.settings.insert("lat".to_string(), format!("{lat:.4}"));
                ws.settings.insert("lon".to_string(), format!("{lon:.4}"));
                ws.weather_search_results.clear();
                ws.weather_status_hint = Some(match ws.locale {
                    UiLocale::ZhCn => format!("已切换到 {city}"),
                    UiLocale::ZhTw | UiLocale::ZhHk => format!("已切換至 {city}"),
                    UiLocale::EnUs => format!("Switched to {city}"),
                });
            }
            WidgetSettingsAction::DetectWeatherLocation { .. } => {
                ws.weather_detecting = true;
                ws.weather_status_hint = Some(
                    tr_loc(
                        ws.locale,
                        "正在自动识别当前位置…",
                        "正在自動偵測目前位置…",
                        "Detecting current location…",
                    )
                    .to_string(),
                );
            }
            WidgetSettingsAction::SearchWeatherCity { query, .. } => {
                ws.weather_searching = true;
                ws.weather_status_hint = Some(match ws.locale {
                    UiLocale::ZhCn => format!("正在搜索「{query}」…"),
                    UiLocale::ZhTw | UiLocale::ZhHk => format!("正在搜尋「{query}」…"),
                    UiLocale::EnUs => format!("Searching \"{query}\"…"),
                });
            }
            WidgetSettingsAction::ClearPhotoFolder { .. } => {
                ws.settings.remove("photo_dir");
            }
            WidgetSettingsAction::SetCardSize { size, .. } => {
                ws.current_size = *size;
            }
            _ => {}
        }
    }
    if let Some(cb) = &st.callbacks.on_widget_settings_action {
        cb(act);
    }
}

pub(super) fn setting_or<'a>(ws: &'a WidgetSettingsState, key: &str, default: &'a str) -> &'a str {
    ws.settings
        .get(key)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
}

pub(super) fn setting_bool(ws: &WidgetSettingsState, key: &str, default: bool) -> bool {
    ws.settings
        .get(key)
        .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

pub(super) fn parse_tasks_from_settings(ws: &WidgetSettingsState) -> Vec<String> {
    let raw = ws.settings.get("tasks_list").map(String::as_str).unwrap_or("");
    if raw.trim().is_empty() {
        return vec![
            tr_loc(ws.locale, "整理今日工作清单", "整理今日工作清單", "Daily tasks").to_string(),
            tr_loc(ws.locale, "回复重要团队消息", "回覆重要團隊訊息", "Reply to team").to_string(),
            tr_loc(ws.locale, "下午项目同步会", "下午專案同步會", "Project sync").to_string(),
        ];
    }
    raw.split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn parse_notes_from_settings(ws: &WidgetSettingsState) -> Vec<(String, String)> {
    let raw = ws.settings.get("notes_list").map(String::as_str).unwrap_or("");
    if raw.trim().is_empty() {
        return vec![
            (
                tr_loc(ws.locale, "产品评审要点", "產品評審要點", "Design Review").to_string(),
                tr_loc(
                    ws.locale,
                    "对齐桌面小组件视觉叠放与拖拽手感",
                    "對齊桌面小元件視覺疊放與拖曳手感",
                    "Refine stack relay motion and drag feel",
                )
                .to_string(),
            ),
            (
                tr_loc(ws.locale, "本周迭代计划", "本週迭代計畫", "Sprint Plan").to_string(),
                tr_loc(
                    ws.locale,
                    "补齐备忘录组件与本地相册目录读取",
                    "補齊備忘錄元件與本機相簿目錄讀取",
                    "Ship Notes widget and fast local photo loading",
                )
                .to_string(),
            ),
            (
                tr_loc(ws.locale, "生活灵感清单", "生活靈感清單", "Ideas List").to_string(),
                tr_loc(
                    ws.locale,
                    "周末整理书桌与摄影素材文件夹",
                    "週末整理書桌與攝影素材資料夾",
                    "Organize desk setup and weekend photo library",
                )
                .to_string(),
            ),
            (
                tr_loc(ws.locale, "阅读摘录笔记", "閱讀摘錄筆記", "Reading Note").to_string(),
                tr_loc(
                    ws.locale,
                    "好的界面应当安静退后，自然呈现信息",
                    "好的介面應當安靜退後，把資訊自然呈現",
                    "Good interfaces recede quietly behind content",
                )
                .to_string(),
            ),
        ];
    }
    raw.split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|line| {
            if let Some((t, b)) = line.split_once('|') {
                (t.trim().to_string(), b.trim().to_string())
            } else {
                (line.to_string(), String::new())
            }
        })
        .collect()
}
