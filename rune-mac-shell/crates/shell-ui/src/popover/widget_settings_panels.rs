//! Schema-driven domain setting sections for [`super::widget_settings`].

use rune::{Color, El, Spring, TextStyle, col, icon, row, text};
use shell_widget_ir::{SfSymbol, WidgetSize};

use crate::i18n::UiLocale;
use crate::widget_renderer::icon_for_sf_symbol;

use super::model::PopoverState;
use super::widget_settings::{
    LocStr, SettingsPalette, TextActionKind, WidgetSettingsAction, WidgetSettingsState,
    emit_action, localize_preset_city_display, option_chip_full, parse_tasks_from_settings,
    pill_btn, render_text_action_bar, setting_bool, setting_or, toggle_row, tr_loc, tr_tuple,
};

enum SettingSchemaItem {
    Choice { title: LocStr, key: &'static str, default: &'static str, gap: f32, chips: &'static [(&'static str, LocStr, &'static str)] },
    Toggle { elem_key: &'static str, label: LocStr, key: &'static str, default: bool },
}

const CLOCK_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("表盘配色风格", "錶盤配色風格", "Dial Style"), key: "dial_style", default: "auto", gap: 6.0, chips: &[
        ("wset-c-auto", ("跟随系统", "跟隨系統", "Auto"), "auto"),
        ("wset-c-dark", ("深色炭灰", "深色炭灰", "Dark"), "dark"),
        ("wset-c-porc", ("陶瓷纯白", "陶瓷純白", "Porcelain"), "porcelain"),
    ] },
    SettingSchemaItem::Choice { title: ("秒针动画模式", "秒針動畫模式", "Second Hand Motion"), key: "sweep_mode", default: "sweep", gap: 6.0, chips: &[
        ("wset-c-sweep", ("连续扫秒", "連續掃秒", "Sweep"), "sweep"),
        ("wset-c-tick", ("按秒跳动", "按秒跳動", "Tick"), "tick"),
        ("wset-c-off", ("隐藏秒针", "隱藏秒針", "Off"), "off"),
    ] },
    SettingSchemaItem::Toggle { elem_key: "wset-c-24h", label: ("使用 24 小时制数字时间", "使用 24 小時制數位時間", "Use 24-hour digital clock"), key: "use_24h", default: true },
];

const SYSTEM_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("数据采样频率", "資料取樣頻率", "Sampling Interval"), key: "refresh_secs", default: "1", gap: 6.0, chips: &[
        ("wset-s-1s", ("1 秒实时", "1 秒即時", "1s Live"), "1"),
        ("wset-s-2s", ("2 秒标准", "2 秒標準", "2s Std"), "2"),
        ("wset-s-5s", ("5 秒节能", "5 秒節能", "5s Eco"), "5"),
    ] },
    SettingSchemaItem::Toggle { elem_key: "wset-s-disk", label: ("显示本地磁盘 C: 占用条", "顯示本機磁碟 C: 使用條", "Show Local Disk C: Bar"), key: "show_disk", default: true },
];

const POMODORO_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("单轮专注时长", "單輪專注時長", "Focus Session"), key: "focus_mins", default: "25", gap: 6.0, chips: &[
        ("wset-p-15", ("15 分钟", "15 分鐘", "15m"), "15"), ("wset-p-25", ("25 分钟", "25 分鐘", "25m"), "25"),
        ("wset-p-45", ("45 分钟", "45 分鐘", "45m"), "45"), ("wset-p-60", ("60 分钟", "60 分鐘", "60m"), "60"),
    ] },
    SettingSchemaItem::Choice { title: ("休息间隔时长", "休息間隔時長", "Break Duration"), key: "break_mins", default: "5", gap: 6.0, chips: &[
        ("wset-pb-5", ("5 分钟", "5 分鐘", "5m"), "5"), ("wset-pb-10", ("10 分钟", "10 分鐘", "10m"), "10"), ("wset-pb-15", ("15 分钟", "15 分鐘", "15m"), "15"),
    ] },
];

const BATTERIES_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("低电量告警阈值", "低電量警示閾值", "Low Battery Alert"), key: "low_threshold", default: "20", gap: 6.0, chips: &[
        ("wset-b-15", ("15%", "15%", "15%"), "15"), ("wset-b-20", ("20%", "20%", "20%"), "20"), ("wset-b-30", ("30%", "30%", "30%"), "30"),
    ] },
    SettingSchemaItem::Toggle { elem_key: "wset-b-names", label: ("显示设备名称标签", "顯示裝置名稱標籤", "Show device names"), key: "show_names", default: true },
];

const DESK_HUB_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Toggle { elem_key: "wset-m-clip", label: ("在卡片底部显示剪贴板摘要", "在卡片底部顯示剪貼簿摘要", "Show clipboard preview at bottom"), key: "show_clipboard", default: false },
];

const STOCKS_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("涨跌红绿配色", "漲跌紅綠配色", "Price Color Scheme"), key: "color_scheme", default: "us", gap: 6.0, chips: &[
        ("wset-st-us", ("绿涨红跌 (美股)", "綠漲紅跌 (美股)", "Green Up (US)"), "us"),
        ("wset-st-cn", ("红涨绿跌 (A股)", "紅漲綠跌 (台/陸股)", "Red Up (CN/TW)"), "cn"),
    ] },
    SettingSchemaItem::Choice { title: ("自选行情组合", "自選行情組合", "Watchlist"), key: "watchlist", default: "tech", gap: 6.0, chips: &[
        ("wset-st-tech", ("科技", "科技", "Tech"), "tech"), ("wset-st-crypto", ("加密", "加密", "Crypto"), "crypto"), ("wset-st-etf", ("指数", "指數", "Index"), "etf"),
    ] },
];

const SHORTCUTS_ITEMS: &[SettingSchemaItem] = &[
    SettingSchemaItem::Choice { title: ("快捷方式预设组", "捷徑預設群組", "Shortcut Preset"), key: "preset", default: "system", gap: 6.0, chips: &[
        ("wset-sc-sys", ("系统日常", "系統日常", "System"), "system"), ("wset-sc-dev", ("效率开发", "效率開發", "Developer"), "dev"),
    ] },
];

fn render_schema_items(ws: &WidgetSettingsState, items: &[SettingSchemaItem], p: &SettingsPalette) -> El {
    let mut c = col().w_full().gap(8.0);
    for item in items {
        c = match item {
            SettingSchemaItem::Choice { title, key, default, gap, chips } => {
                let cur = setting_or(ws, key, default);
                let mut r = row().w_full().gap(*gap);
                for (ek, lbl, val) in *chips {
                    r = r.child(option_chip_full(ek, tr_tuple(p.locale, *lbl), cur == *val, ws.instance_id, key, val, p));
                }
                c.child(text(tr_tuple(p.locale, *title)).font(TextStyle::new(11.5, 650.0)).color(p.sec)).child(r)
            }
            SettingSchemaItem::Toggle { elem_key, label, key, default } => {
                c.child(toggle_row(elem_key, tr_tuple(p.locale, *label), setting_bool(ws, key, *default), ws.instance_id, key, p))
            }
        };
    }
    c
}

pub(super) fn render_domain_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    match ws.widget_id.as_str() {
        "weather_air" => render_weather_section(s, ws, p),
        "clock_calendar" => render_schema_items(ws, CLOCK_ITEMS, p),
        "system_pulse" => render_schema_items(ws, SYSTEM_ITEMS, p),
        "focus_pomodoro" => render_schema_items(ws, POMODORO_ITEMS, p),
        "reminders_tasks" => render_reminders_section(s, ws, p),
        "batteries_devices" => render_schema_items(ws, BATTERIES_ITEMS, p),
        "desk_hub" => render_schema_items(ws, DESK_HUB_ITEMS, p),
        "stocks_crypto" => render_schema_items(ws, STOCKS_ITEMS, p),
        "photos_memories" => render_photos_section(s, ws, p),
        "notes_quick" => render_notes_section(s, ws, p),
        _ => render_schema_items(ws, SHORTCUTS_ITEMS, p),
    }
}

fn render_weather_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    const PRESETS: [(&str, &str, &str, f64, f64); 8] = [
        ("上海", "上海", "Shanghai", 31.2304, 121.4737), ("北京", "北京", "Beijing", 39.9042, 116.4074),
        ("深圳", "深圳", "Shenzhen", 22.5431, 114.0579), ("杭州", "杭州", "Hangzhou", 30.2741, 120.1551),
        ("成都", "成都", "Chengdu", 30.5728, 104.0668), ("东京", "東京", "Tokyo", 35.6762, 139.6503),
        ("伦敦", "倫敦", "London", 51.5074, -0.1278), ("纽约", "紐約", "New York", 40.7128, -74.0060),
    ];
    let (inst_id, loc) = (ws.instance_id, p.locale);
    let (is_auto, city_lbl) = (setting_or(ws, "location_mode", "auto") != "manual", localize_preset_city_display(setting_or(ws, "city", "上海"), loc));
    let (unit, show_details) = (setting_or(ws, "unit", "c"), setting_bool(ws, "show_details", true));
    let mode_row = row().w_full().gap(6.0)
        .child(option_chip_full("wset-w-auto", tr_loc(loc, "自动当前定位", "自動目前定位", "Auto Location"), is_auto, inst_id, "location_mode", "auto", p))
        .child(option_chip_full("wset-w-manual", tr_loc(loc, "手动设置城市", "手動設定城市", "Manual City"), !is_auto, inst_id, "location_mode", "manual", p));
    let heading = match (is_auto, loc) {
        (true, UiLocale::ZhCn) => format!("当前位置：{city_lbl}"), (true, UiLocale::ZhTw | UiLocale::ZhHk) => format!("目前位置：{city_lbl}"), (true, UiLocale::EnUs) => format!("Current: {city_lbl}"),
        (false, UiLocale::ZhCn | UiLocale::ZhTw | UiLocale::ZhHk) => format!("已选城市：{city_lbl}"), (false, UiLocale::EnUs) => format!("Selected: {city_lbl}"),
    };
    let coords = format!("{} {}, {}", tr_loc(loc, "坐标", "座標", "Coords"), setting_or(ws, "lat", "31.2304"), setting_or(ws, "lon", "121.4737"));
    let reloc = if ws.weather_detecting { tr_loc(loc, "定位中…", "定位中…", "Locating…") } else { tr_loc(loc, "重新定位", "重新定位", "Relocate") };
    let loc_card = row().w_full().padding(10.0).gap(8.0).items_center().radius(10.0).fill(p.card_bg).border(1.0, p.border)
        .child(icon(icon_for_sf_symbol(SfSymbol::MapPin), 16.0).color(p.accent))
        .child(col().grow(1.0).min_w(0.0).gap(1.0)
            .child(text(heading).font(TextStyle::new(12.5, 650.0)).color(p.pri).truncate())
            .child(text(ws.weather_status_hint.clone().unwrap_or(coords)).font(TextStyle::new(10.8, 450.0)).color(p.sec).truncate()))
        .child(row().key("wset-w-detect").role("button").label(tr_loc(loc, "重新定位", "重新定位", "Relocate")).h(26.0).px(10.0).gap(4.0).center().radius(13.0)
            .fill(p.accent.alpha(0.16)).hover(p.accent.alpha(0.26)).hit().on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::DetectWeatherLocation { instance_id: inst_id }))
            .motion(Spring::NONE).child(icon(icon_for_sf_symbol(SfSymbol::Refresh), 11.0).color(p.accent)).child(text(reloc).font(TextStyle::new(11.0, 620.0)).color(p.accent)));
    let search_bar = render_text_action_bar("wset-w-search", s, tr_loc(loc, "输入城市名（如 北京 / Tokyo / London）", "輸入城市名（如 台北 / Tokyo / London）", "Search city (e.g. Tokyo / London)"),
        if ws.weather_searching { tr_loc(loc, "搜索中", "搜尋中", "Searching") } else { tr_loc(loc, "搜索", "搜尋", "Search") }, inst_id, TextActionKind::SearchWeatherCity, p);

    let mut out = col().w_full().gap(8.0).child(mode_row).child(loc_card).child(search_bar);
    if !ws.weather_search_results.is_empty() {
        let mut box_ = col().w_full().gap(4.0).padding(6.0).radius(10.0).fill(p.card_bg).border(1.0, p.border);
        for (idx, item) in ws.weather_search_results.iter().enumerate() {
            let (cn, lat, lon) = (item.name.clone(), item.lat, item.lon);
            let sub = if item.subtitle.is_empty() { format!("{:.2}, {:.2}", lat, lon) } else { item.subtitle.clone() };
            box_ = box_.child(row().key(format!("wset-w-res-{idx}")).role("button").label(cn.clone()).w_full().h(30.0).px(8.0).gap(6.0).items_center().radius(7.0)
                .hover(p.hover_bg).hit().on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::SelectWeatherCity { instance_id: inst_id, city: cn.clone(), lat, lon }))
                .motion(Spring::NONE).child(text(item.name.clone()).font(TextStyle::new(12.0, 600.0)).color(p.pri)).child(text(sub).font(TextStyle::new(11.0, 450.0)).color(p.muted).grow(1.0).truncate()));
        }
        out = out.child(box_);
    }
    let (mut r1, mut r2) = (row().w_full().gap(5.0), row().w_full().gap(5.0));
    for (idx, &(cn, tw, en, lat, lon)) in PRESETS.iter().enumerate() {
        let lbl = tr_loc(loc, cn, tw, en);
        let active = !is_auto && (city_lbl == cn || city_lbl == tw || city_lbl.eq_ignore_ascii_case(en));
        let owned = lbl.to_string();
        let chip = pill_btn(&format!("wset-w-pre-{idx}"), lbl, 24.0, active, true, p, move |st| emit_action(st, WidgetSettingsAction::SelectWeatherCity { instance_id: inst_id, city: owned.clone(), lat, lon }));
        if idx < 4 { r1 = r1.child(chip); } else { r2 = r2.child(chip); }
    }
    out.child(text(tr_loc(loc, "常用城市直达", "常用城市直達", "Quick Cities")).font(TextStyle::new(11.0, 600.0)).color(p.sec)).child(r1).child(r2)
        .child(text(tr_loc(loc, "温度单位与详情", "溫度單位與詳情", "Units & Details")).font(TextStyle::new(11.0, 600.0)).color(p.sec))
        .child(row().w_full().gap(6.0).child(option_chip_full("wset-u-c", tr_loc(loc, "摄氏度 °C", "攝氏 °C", "Celsius °C"), unit != "f", inst_id, "unit", "c", p))
            .child(option_chip_full("wset-u-f", tr_loc(loc, "华氏度 °F", "華氏 °F", "Fahrenheit °F"), unit == "f", inst_id, "unit", "f", p)))
        .child(toggle_row("wset-w-details", tr_loc(loc, "显示降雨提示与湿度风速", "顯示降雨提示與濕度風速", "Show rain hint, humidity & wind"), show_details, inst_id, "show_details", p))
}

fn render_reminders_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    let (inst_id, loc) = (ws.instance_id, p.locale);
    let mut list = col().w_full().gap(6.0)
        .child(text(tr_loc(loc, "当前待办清单", "目前待辦清單", "Tasks List")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(render_text_action_bar("wset-rem-add", s, tr_loc(loc, "输入新待办事项…", "輸入新待辦事項…", "Add new task…"), tr_loc(loc, "添加", "新增", "Add"), inst_id, TextActionKind::AddReminderTask, p));
    for (idx, item) in parse_tasks_from_settings(ws).into_iter().enumerate() {
        list = list.child(row().key(format!("wset-rem-row-{idx}")).w_full().min_h(32.0).px(10.0).gap(8.0).items_center().radius(9.0).fill(p.card_bg).border(1.0, p.border)
            .child(text(item).font(TextStyle::new(12.0, 500.0)).color(p.pri).grow(1.0).truncate())
            .child(row().key(format!("wset-rem-del-{idx}")).role("button").label(tr_loc(loc, "删除待办", "刪除待辦", "Remove Task")).size(24.0, 24.0).center().radius(12.0)
                .hover(p.hover_bg).hit().on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::RemoveReminderTask { instance_id: inst_id, index: idx }))
                .motion(Spring::NONE).child(icon(icon_for_sf_symbol(SfSymbol::Trash), 12.0).color(p.danger))));
    }
    list
}

fn render_photos_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    const PHOTO_ITEMS: &[SettingSchemaItem] = &[
        SettingSchemaItem::Choice { title: ("轮播切换周期", "輪播切換週期", "Slideshow Interval"), key: "interval_secs", default: "180", gap: 5.0, chips: &[
            ("wset-ph-i30", ("30秒", "30秒", "30s"), "30"), ("wset-ph-i180", ("3分钟", "3分鐘", "3m"), "180"),
            ("wset-ph-i600", ("10分钟", "10分鐘", "10m"), "600"), ("wset-ph-i0", ("手动", "手動", "Manual"), "0"),
        ] },
        SettingSchemaItem::Toggle { elem_key: "wset-ph-cap-tog", label: ("在照片底部显示标题与日期", "在照片底部顯示標題與日期", "Show caption and date overlay"), key: "show_caption", default: true },
        SettingSchemaItem::Choice { title: ("精选兜底渐变主题", "精選兜底漸層主題", "Fallback Gradient Theme"), key: "theme", default: "sunset", gap: 5.0, chips: &[
            ("wset-ph-sun", ("晚霞", "晚霞", "Sunset"), "sunset"), ("wset-ph-alp", ("雪山", "雪山", "Alpine"), "alpine"),
            ("wset-ph-for", ("森境", "森境", "Forest"), "forest"), ("wset-ph-mid", ("极夜", "極夜", "Midnight"), "midnight"),
        ] },
    ];
    let (inst_id, loc, photo_dir) = (ws.instance_id, p.locale, setting_or(ws, "photo_dir", ""));
    let dir_txt = if photo_dir.is_empty() { tr_loc(loc, "未指定目录（当前展示内置渐变主题）", "未指定目錄（目前顯示內建漸層主題）", "No folder set (showing curated gradient theme)") } else { photo_dir };
    let mut folder_btns = row().w_full().gap(6.0).child(row().key("wset-ph-pick").role("button").label(tr_loc(loc, "选择照片目录", "選擇照片目錄", "Choose Photo Folder")).grow(1.0).h(28.0).px(10.0).gap(6.0).center().radius(8.0)
        .fill(p.accent).hover(p.accent).hit().on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::PickPhotoFolder { instance_id: inst_id }))
        .motion(Spring::NONE).child(icon(icon_for_sf_symbol(SfSymbol::Folder), 12.5).color(Color::WHITE)).child(text(tr_loc(loc, "选择照片目录…", "選擇照片目錄…", "Choose Folder…")).font(TextStyle::new(11.5, 640.0)).color(Color::WHITE)));
    if !photo_dir.is_empty() {
        folder_btns = folder_btns.child(row().key("wset-ph-clear").role("button").label(tr_loc(loc, "清除目录", "清除目錄", "Clear Folder")).h(28.0).px(10.0).center().radius(8.0)
            .fill(p.card_bg).hover(p.hover_bg).border(1.0, p.border).hit().on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::ClearPhotoFolder { instance_id: inst_id }))
            .motion(Spring::NONE).child(text(tr_loc(loc, "清除", "清除", "Clear")).font(TextStyle::new(11.5, 600.0)).color(p.danger)));
    }
    let quick_dirs = row().w_full().gap(6.0)
        .child(quick_photo_chip("pictures", tr_loc(loc, "图片目录", "圖片目錄", "Pictures"), inst_id, p))
        .child(quick_photo_chip("desktop", tr_loc(loc, "桌面", "桌面", "Desktop"), inst_id, p))
        .child(quick_photo_chip("downloads", tr_loc(loc, "下载", "下載", "Downloads"), inst_id, p));
    col().w_full().gap(8.0)
        .child(text(tr_loc(loc, "本地照片目录", "本機照片目錄", "Local Photo Folder")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(row().w_full().min_h(32.0).px(10.0).py(6.0).gap(7.0).items_center().radius(9.0).fill(p.card_bg).border(1.0, p.border)
            .child(icon(icon_for_sf_symbol(SfSymbol::Photo), 13.0).color(p.accent)).child(text(dir_txt).font(TextStyle::new(11.5, 520.0)).color(if photo_dir.is_empty() { p.muted } else { p.pri }).grow(1.0).truncate()))
        .child(folder_btns).child(quick_dirs)
        .child(render_text_action_bar("wset-ph-dir", s, tr_loc(loc, "或粘贴照片文件夹路径…", "或貼上照片資料夾路徑…", "Or paste photo folder path…"), tr_loc(loc, "应用", "套用", "Apply"), inst_id, TextActionKind::SavePhotoFolder, p))
        .child(render_schema_items(ws, PHOTO_ITEMS, p))
        .child(text(tr_loc(loc, "自定义首图标题", "自訂首圖標題", "Custom Photo Caption")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(render_text_action_bar("wset-ph-cap", s, tr_loc(loc, "输入回忆卡片标题…", "輸入回憶卡片標題…", "Enter photo caption…"), tr_loc(loc, "应用", "套用", "Apply"), inst_id, TextActionKind::SavePhotoCaption, p))
}

fn quick_photo_chip(kind: &str, label: &str, inst_id: u64, p: &SettingsPalette) -> El {
    let k_owned = kind.to_string();
    row().key(format!("wset-ph-q-{kind}")).role("button").label(label).grow(1.0).h(25.0).center().radius(7.0)
        .fill(p.card_bg).hover(p.hover_bg).border(1.0, p.border).hit()
        .on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::SelectKnownPhotoDir { instance_id: inst_id, kind: k_owned.clone() }))
        .motion(Spring::NONE).child(text(label).font(TextStyle::new(11.0, 580.0)).color(p.pri))
}

fn render_notes_section(s: &PopoverState, ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    const NOTE_CHOICES: &[SettingSchemaItem] = &[
        SettingSchemaItem::Choice { title: ("正文字号", "正文字級", "Text Size"), key: "font_size", default: "medium", gap: 6.0, chips: &[
            ("wset-nfs-sm", ("小", "小", "Small"), "small"), ("wset-nfs-md", ("标准", "標準", "Medium"), "medium"), ("wset-nfs-lg", ("大", "大", "Large"), "large"),
        ] },
        SettingSchemaItem::Choice { title: ("便签外观纸色", "便籤外觀紙色", "Note Paper Style"), key: "paper_tint", default: "paper", gap: 6.0, chips: &[
            ("wset-npt-paper", ("经典纸面", "經典紙面", "Paper"), "paper"), ("wset-npt-glass", ("液态玻璃", "液態玻璃", "Liquid Glass"), "glass"), ("wset-npt-warm", ("暖黄便签", "暖黃便籤", "Warm Note"), "warm"),
        ] },
    ];
    let (inst_id, loc) = (ws.instance_id, p.locale);
    let title = ws.settings.get("title").map(String::as_str).filter(|v| !v.is_empty()).unwrap_or_else(|| setting_or(ws, "folder_name", "__quick__"));
    let chars = ws.settings.get("note_text").map_or(0, |t| t.chars().count());
    let summary = match loc {
        UiLocale::ZhCn => format!("当前已记录 {chars} 字（点击桌面卡片可直接输入）"),
        UiLocale::ZhTw | UiLocale::ZhHk => format!("目前已記錄 {chars} 字（點擊桌面小工具可直接輸入）"),
        UiLocale::EnUs => format!("{chars} chars (click desktop widget to type directly)"),
    };
    col().w_full().gap(8.0)
        .child(text(tr_loc(loc, "速记便签标题", "速記便籤標題", "Notepad Title")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(row().w_full().gap(6.0)
            .child(option_chip_full("wset-nf-quick", tr_loc(loc, "快速备忘录", "快速備忘錄", "Quick Notes"), title == "__quick__" || title == "快速备忘录", inst_id, "title", "__quick__", p))
            .child(option_chip_full("wset-nf-work", tr_loc(loc, "工作笔记", "工作筆記", "Work Notes"), title == "__work__" || title == "工作笔记", inst_id, "title", "__work__", p))
            .child(option_chip_full("wset-nf-idea", tr_loc(loc, "灵感收集", "靈感收集", "Ideas"), title == "__idea__" || title == "灵感收集", inst_id, "title", "__idea__", p)))
        .child(render_text_action_bar("wset-note-title", s, tr_loc(loc, "输入自定义便签标题…", "輸入自訂便籤標題…", "Custom notepad title…"), tr_loc(loc, "应用", "套用", "Apply"), inst_id, TextActionKind::SaveNoteTitle, p))
        .child(render_schema_items(ws, NOTE_CHOICES, p))
        .child(row().w_full().min_h(34.0).px(10.0).gap(8.0).items_center().radius(9.0).fill(p.card_bg).border(1.0, p.border)
            .child(text(summary).font(TextStyle::new(11.5, 500.0)).color(p.sec).grow(1.0).truncate())
            .child(row().key("wset-note-clear").role("button").label(tr_loc(loc, "清空内容", "清空內容", "Clear")).h(24.0).px(10.0).center().radius(12.0)
                .fill(p.card_bg).hover(p.hover_bg).border(1.0, p.border).hit()
                .on_press(move |st: &mut PopoverState| emit_action(st, WidgetSettingsAction::ClearNoteText { instance_id: inst_id }))
                .motion(Spring::NONE).child(text(tr_loc(loc, "清空", "清空", "Clear")).font(TextStyle::new(11.0, 620.0)).color(p.danger))))
}

pub(super) fn render_card_size_group(card_id: u64, ws: &WidgetSettingsState, label_txt: &str, p: &SettingsPalette) -> El {
    let mut r = row().w_full().gap(6.0);
    for (idx, sz) in ws.supported_sizes.iter().copied().filter(|s| matches!(s, WidgetSize::Small | WidgetSize::Medium | WidgetSize::Large | WidgetSize::XLarge)).enumerate() {
        let lbl = match sz {
            WidgetSize::Small => tr_loc(p.locale, "小 (S)", "小 (S)", "Small (S)"), WidgetSize::Medium => tr_loc(p.locale, "中 (M)", "中 (M)", "Medium (M)"),
            WidgetSize::Large => tr_loc(p.locale, "大 (L)", "大 (L)", "Large (L)"), WidgetSize::XLarge => tr_loc(p.locale, "特大 (XL)", "特大 (XL)", "XL"), _ => continue,
        };
        r = r.child(pill_btn(&format!("wset-sz-{idx}"), lbl, 28.0, ws.current_size == sz, true, p, move |st| emit_action(st, WidgetSettingsAction::SetCardSize { card_id, size: sz })));
    }
    col().w_full().gap(6.0).pt(4.0).child(text(label_txt).font(TextStyle::new(11.5, 650.0)).color(p.sec)).child(r)
}
