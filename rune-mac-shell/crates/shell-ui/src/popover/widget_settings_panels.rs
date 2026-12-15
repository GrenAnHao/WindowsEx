//! Per-widget domain setting sections for [`super::widget_settings`].

use rune::{Color, El, Spring, TextStyle, col, icon, row, text};
use shell_widget_ir::{SfSymbol, WidgetSize};

use super::model::PopoverState;
use super::widget_settings::{
    SettingsPalette, TextActionKind, WidgetSettingsAction, WidgetSettingsCityItem,
    WidgetSettingsState, emit_action, option_chip_full, parse_tasks_from_settings,
    render_text_action_bar, setting_bool, setting_or, toggle_row, tr_loc,
};
use crate::widget_renderer::icon_for_sf_symbol;

pub(super) fn render_weather_search_results(
    inst_id: u64,
    results: &[WidgetSettingsCityItem],
    p: &SettingsPalette,
) -> El {
    let mut results_box = col()
        .w_full()
        .gap(4.0)
        .padding(6.0)
        .radius(10.0)
        .fill(p.card_bg)
        .border(1.0, p.border);
    for (idx, item) in results.iter().enumerate() {
        let cname = item.name.clone();
        let clat = item.lat;
        let clon = item.lon;
        let sub = if item.subtitle.is_empty() {
            format!("{:.2}, {:.2}", item.lat, item.lon)
        } else {
            item.subtitle.clone()
        };
        results_box = results_box.child(
            row()
                .key(format!("wset-w-res-{idx}"))
                .role("button")
                .label(cname.clone())
                .w_full()
                .h(30.0)
                .px(8.0)
                .gap(6.0)
                .items_center()
                .radius(7.0)
                .hover(p.hover_bg)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(
                        st,
                        WidgetSettingsAction::SelectWeatherCity {
                            instance_id: inst_id,
                            city: cname.clone(),
                            lat: clat,
                            lon: clon,
                        },
                    );
                })
                .motion(Spring::NONE)
                .child(
                    text(item.name.clone())
                        .font(TextStyle::new(12.0, 600.0))
                        .color(p.pri),
                )
                .child(
                    text(sub)
                        .font(TextStyle::new(11.0, 450.0))
                        .color(p.muted)
                        .grow(1.0)
                        .truncate(),
                ),
        );
    }
    results_box
}

pub(super) fn render_weather_presets_and_unit(
    inst_id: u64,
    is_auto: bool,
    city_lbl: &str,
    unit: &str,
    show_details: bool,
    p: &SettingsPalette,
) -> El {
    const PRESETS: [(&str, &str, &str, f64, f64); 8] = [
        ("上海", "上海", "Shanghai", 31.2304, 121.4737),
        ("北京", "北京", "Beijing", 39.9042, 116.4074),
        ("深圳", "深圳", "Shenzhen", 22.5431, 114.0579),
        ("杭州", "杭州", "Hangzhou", 30.2741, 120.1551),
        ("成都", "成都", "Chengdu", 30.5728, 104.0668),
        ("东京", "東京", "Tokyo", 35.6762, 139.6503),
        ("伦敦", "倫敦", "London", 51.5074, -0.1278),
        ("纽约", "紐約", "New York", 40.7128, -74.0060),
    ];
    let loc = p.locale;
    let mut r1 = row().w_full().gap(5.0);
    let mut r2 = row().w_full().gap(5.0);
    for (idx, &(cn, tw, en, clat, clon)) in PRESETS.iter().enumerate() {
        let cname = tr_loc(loc, cn, tw, en);
        let active = !is_auto && (city_lbl == cn || city_lbl == tw || city_lbl.eq_ignore_ascii_case(en));
        let name_owned = cname.to_string();
        let chip = row()
            .key(format!("wset-w-pre-{idx}"))
            .role("button")
            .label(cname)
            .grow(1.0)
            .h(24.0)
            .center()
            .radius(7.0)
            .fill(if active { p.accent } else { p.card_bg })
            .hover(if active { p.accent } else { p.hover_bg })
            .hit()
            .on_press(move |st: &mut PopoverState| {
                emit_action(
                    st,
                    WidgetSettingsAction::SelectWeatherCity {
                        instance_id: inst_id,
                        city: name_owned.clone(),
                        lat: clat,
                        lon: clon,
                    },
                );
            })
            .motion(Spring::NONE)
            .child(
                text(cname)
                    .font(TextStyle::new(11.0, 600.0))
                    .color(if active { Color::WHITE } else { p.pri }),
            );
        if idx < 4 {
            r1 = r1.child(chip);
        } else {
            r2 = r2.child(chip);
        }
    }
    col()
        .w_full()
        .gap(8.0)
        .child(text(tr_loc(loc, "常用城市直达", "常用城市直達", "Quick Cities")).font(TextStyle::new(11.0, 600.0)).color(p.sec))
        .child(r1)
        .child(r2)
        .child(text(tr_loc(loc, "温度单位与详情", "溫度單位與詳情", "Units & Details")).font(TextStyle::new(11.0, 600.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-u-c", tr_loc(loc, "摄氏度 °C", "攝氏 °C", "Celsius °C"), unit != "f", inst_id, "unit", "c", p))
                .child(option_chip_full("wset-u-f", tr_loc(loc, "华氏度 °F", "華氏 °F", "Fahrenheit °F"), unit == "f", inst_id, "unit", "f", p)),
        )
        .child(toggle_row(
            "wset-w-details",
            tr_loc(loc, "显示降雨提示与湿度风速", "顯示降雨提示與濕度風速", "Show rain hint, humidity & wind"),
            show_details,
            inst_id,
            "show_details",
            p,
        ))
}

pub(super) fn render_clock_section(ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    let inst_id = ws.instance_id;
    let dial = setting_or(ws, "dial_style", "auto");
    let sweep = setting_or(ws, "sweep_mode", "sweep");
    let use_24h = setting_bool(ws, "use_24h", true);

    let loc = p.locale;
    col()
        .w_full()
        .gap(8.0)
        .child(text(tr_loc(loc, "表盘配色风格", "錶盤配色風格", "Dial Style")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-c-auto", tr_loc(loc, "跟随系统", "跟隨系統", "Auto"), dial == "auto", inst_id, "dial_style", "auto", p))
                .child(option_chip_full("wset-c-dark", tr_loc(loc, "深色炭灰", "深色炭灰", "Dark"), dial == "dark", inst_id, "dial_style", "dark", p))
                .child(option_chip_full("wset-c-porc", tr_loc(loc, "陶瓷纯白", "陶瓷純白", "Porcelain"), dial == "porcelain", inst_id, "dial_style", "porcelain", p)),
        )
        .child(text(tr_loc(loc, "秒针动画模式", "秒針動畫模式", "Second Hand Motion")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-c-sweep", tr_loc(loc, "连续扫秒", "連續掃秒", "Sweep"), sweep == "sweep", inst_id, "sweep_mode", "sweep", p))
                .child(option_chip_full("wset-c-tick", tr_loc(loc, "按秒跳动", "按秒跳動", "Tick"), sweep == "tick", inst_id, "sweep_mode", "tick", p))
                .child(option_chip_full("wset-c-off", tr_loc(loc, "隐藏秒针", "隱藏秒針", "Off"), sweep == "off", inst_id, "sweep_mode", "off", p)),
        )
        .child(toggle_row("wset-c-24h", tr_loc(loc, "使用 24 小时制数字时间", "使用 24 小時制數位時間", "Use 24-hour digital clock"), use_24h, inst_id, "use_24h", p))
}

pub(super) fn render_system_section(ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    let inst_id = ws.instance_id;
    let refresh = setting_or(ws, "refresh_secs", "1");
    let show_disk = setting_bool(ws, "show_disk", true);

    let loc = p.locale;
    col()
        .w_full()
        .gap(8.0)
        .child(text(tr_loc(loc, "数据采样频率", "資料取樣頻率", "Sampling Interval")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-s-1s", tr_loc(loc, "1 秒实时", "1 秒即時", "1s Live"), refresh == "1", inst_id, "refresh_secs", "1", p))
                .child(option_chip_full("wset-s-2s", tr_loc(loc, "2 秒标准", "2 秒標準", "2s Std"), refresh == "2", inst_id, "refresh_secs", "2", p))
                .child(option_chip_full("wset-s-5s", tr_loc(loc, "5 秒节能", "5 秒節能", "5s Eco"), refresh == "5", inst_id, "refresh_secs", "5", p)),
        )
        .child(toggle_row("wset-s-disk", tr_loc(loc, "显示本地磁盘 C: 占用条", "顯示本機磁碟 C: 使用條", "Show Local Disk C: Bar"), show_disk, inst_id, "show_disk", p))
}

pub(super) fn render_pomodoro_section(ws: &WidgetSettingsState, p: &SettingsPalette) -> El {
    let inst_id = ws.instance_id;
    let focus_m = setting_or(ws, "focus_mins", "25");
    let break_m = setting_or(ws, "break_mins", "5");

    let loc = p.locale;
    col()
        .w_full()
        .gap(8.0)
        .child(text(tr_loc(loc, "单轮专注时长", "單輪專注時長", "Focus Session")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-p-15", tr_loc(loc, "15 分钟", "15 分鐘", "15m"), focus_m == "15", inst_id, "focus_mins", "15", p))
                .child(option_chip_full("wset-p-25", tr_loc(loc, "25 分钟", "25 分鐘", "25m"), focus_m == "25", inst_id, "focus_mins", "25", p))
                .child(option_chip_full("wset-p-45", tr_loc(loc, "45 分钟", "45 分鐘", "45m"), focus_m == "45", inst_id, "focus_mins", "45", p))
                .child(option_chip_full("wset-p-60", tr_loc(loc, "60 分钟", "60 分鐘", "60m"), focus_m == "60", inst_id, "focus_mins", "60", p)),
        )
        .child(text(tr_loc(loc, "休息间隔时长", "休息間隔時長", "Break Duration")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-pb-5", tr_loc(loc, "5 分钟", "5 分鐘", "5m"), break_m == "5", inst_id, "break_mins", "5", p))
                .child(option_chip_full("wset-pb-10", tr_loc(loc, "10 分钟", "10 分鐘", "10m"), break_m == "10", inst_id, "break_mins", "10", p))
                .child(option_chip_full("wset-pb-15", tr_loc(loc, "15 分钟", "15 分鐘", "15m"), break_m == "15", inst_id, "break_mins", "15", p)),
        )
}

pub(super) fn render_reminders_section(
    s: &PopoverState,
    ws: &WidgetSettingsState,
    p: &SettingsPalette,
) -> El {
    let inst_id = ws.instance_id;
    let loc = p.locale;
    let tasks = parse_tasks_from_settings(ws);
    let add_bar = render_text_action_bar(
        "wset-rem-add",
        s,
        tr_loc(loc, "输入新待办事项…", "輸入新待辦事項…", "Add new task…"),
        tr_loc(loc, "添加", "新增", "Add"),
        inst_id,
        TextActionKind::AddReminderTask,
        p,
    );

    let mut list = col()
        .w_full()
        .gap(6.0)
        .child(text(tr_loc(loc, "当前待办清单", "目前待辦清單", "Tasks List")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(add_bar);

    for (idx, item) in tasks.into_iter().enumerate() {
        list = list.child(
            row()
                .key(format!("wset-rem-row-{idx}"))
                .w_full()
                .min_h(32.0)
                .px(10.0)
                .gap(8.0)
                .items_center()
                .radius(9.0)
                .fill(p.card_bg)
                .border(1.0, p.border)
                .child(
                    text(item)
                        .font(TextStyle::new(12.0, 500.0))
                        .color(p.pri)
                        .grow(1.0)
                        .truncate(),
                )
                .child(
                    row()
                        .key(format!("wset-rem-del-{idx}"))
                        .role("button")
                        .label(tr_loc(loc, "删除待办", "刪除待辦", "Remove Task"))
                        .size(24.0, 24.0)
                        .center()
                        .radius(12.0)
                        .hover(p.hover_bg)
                        .hit()
                        .on_press(move |st: &mut PopoverState| {
                            emit_action(
                                st,
                                WidgetSettingsAction::RemoveReminderTask {
                                    instance_id: inst_id,
                                    index: idx,
                                },
                            );
                        })
                        .motion(Spring::NONE)
                        .child(icon(icon_for_sf_symbol(SfSymbol::Trash), 12.0).color(p.danger)),
                ),
        );
    }
    list
}

pub(super) fn render_other_widget_section(
    s: &PopoverState,
    ws: &WidgetSettingsState,
    p: &SettingsPalette,
) -> El {
    let inst_id = ws.instance_id;
    let loc = p.locale;
    match ws.widget_id.as_str() {
        "batteries_devices" => {
            let thresh = setting_or(ws, "low_threshold", "20");
            let show_names = setting_bool(ws, "show_names", true);
            col()
                .w_full()
                .gap(8.0)
                .child(text(tr_loc(loc, "低电量告警阈值", "低電量警示閾值", "Low Battery Alert")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(option_chip_full("wset-b-15", "15%", thresh == "15", inst_id, "low_threshold", "15", p))
                        .child(option_chip_full("wset-b-20", "20%", thresh == "20", inst_id, "low_threshold", "20", p))
                        .child(option_chip_full("wset-b-30", "30%", thresh == "30", inst_id, "low_threshold", "30", p)),
                )
                .child(toggle_row("wset-b-names", tr_loc(loc, "显示设备名称标签", "顯示裝置名稱標籤", "Show device names"), show_names, inst_id, "show_names", p))
        }
        "desk_hub" => {
            let show_clip = setting_bool(ws, "show_clipboard", false);
            col()
                .w_full()
                .gap(8.0)
                .child(toggle_row("wset-m-clip", tr_loc(loc, "在卡片底部显示剪贴板摘要", "在卡片底部顯示剪貼簿摘要", "Show clipboard preview at bottom"), show_clip, inst_id, "show_clipboard", p))
        }
        "stocks_crypto" => {
            let scheme = setting_or(ws, "color_scheme", "us");
            let list = setting_or(ws, "watchlist", "tech");
            col()
                .w_full()
                .gap(8.0)
                .child(text(tr_loc(loc, "涨跌红绿配色", "漲跌紅綠配色", "Price Color Scheme")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(option_chip_full("wset-st-us", tr_loc(loc, "绿涨红跌 (美股)", "綠漲紅跌 (美股)", "Green Up (US)"), scheme == "us", inst_id, "color_scheme", "us", p))
                        .child(option_chip_full("wset-st-cn", tr_loc(loc, "红涨绿跌 (A股)", "紅漲綠跌 (台/陸股)", "Red Up (CN/TW)"), scheme == "cn", inst_id, "color_scheme", "cn", p)),
                )
                .child(text(tr_loc(loc, "自选行情组合", "自選行情組合", "Watchlist")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(option_chip_full("wset-st-tech", tr_loc(loc, "科技", "科技", "Tech"), list == "tech", inst_id, "watchlist", "tech", p))
                        .child(option_chip_full("wset-st-crypto", tr_loc(loc, "加密", "加密", "Crypto"), list == "crypto", inst_id, "watchlist", "crypto", p))
                        .child(option_chip_full("wset-st-etf", tr_loc(loc, "指数", "指數", "Index"), list == "etf", inst_id, "watchlist", "etf", p)),
                )
        }
        "photos_memories" => render_photos_section(s, ws, p),
        "notes_quick" => render_notes_section(s, ws, p),
        _ => {
            let preset = setting_or(ws, "preset", "system");
            col()
                .w_full()
                .gap(8.0)
                .child(text(tr_loc(loc, "快捷方式预设组", "捷徑預設群組", "Shortcut Preset")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .child(option_chip_full("wset-sc-sys", tr_loc(loc, "系统日常", "系統日常", "System"), preset == "system", inst_id, "preset", "system", p))
                        .child(option_chip_full("wset-sc-dev", tr_loc(loc, "效率开发", "效率開發", "Developer"), preset == "dev", inst_id, "preset", "dev", p)),
                )
        }
    }
}

fn render_photos_section(
    s: &PopoverState,
    ws: &WidgetSettingsState,
    p: &SettingsPalette,
) -> El {
    let inst_id = ws.instance_id;
    let loc = p.locale;
    let photo_dir = setting_or(ws, "photo_dir", "");
    let interval = setting_or(ws, "interval_secs", "180");
    let show_caption = setting_bool(ws, "show_caption", true);
    let theme = setting_or(ws, "theme", "sunset");
    let dir_display = if photo_dir.is_empty() {
        tr_loc(loc, "未指定目录（当前展示内置渐变主题）", "未指定目錄（目前顯示內建漸層主題）", "No folder set (showing curated gradient theme)").to_string()
    } else {
        photo_dir.to_string()
    };

    let mut folder_btns = row()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .key("wset-ph-pick")
                .role("button")
                .label(tr_loc(loc, "选择照片目录", "選擇照片目錄", "Choose Photo Folder"))
                .grow(1.0)
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center()
                .radius(8.0)
                .fill(p.accent)
                .hover(p.accent)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::PickPhotoFolder { instance_id: inst_id });
                })
                .motion(Spring::NONE)
                .child(icon(icon_for_sf_symbol(SfSymbol::Folder), 12.5).color(Color::WHITE))
                .child(
                    text(tr_loc(loc, "选择照片目录…", "選擇照片目錄…", "Choose Folder…"))
                        .font(TextStyle::new(11.5, 640.0))
                        .color(Color::WHITE),
                ),
        );
    if !photo_dir.is_empty() {
        folder_btns = folder_btns.child(
            row()
                .key("wset-ph-clear")
                .role("button")
                .label(tr_loc(loc, "清除目录", "清除目錄", "Clear Folder"))
                .h(28.0)
                .px(10.0)
                .center()
                .radius(8.0)
                .fill(p.card_bg)
                .hover(p.hover_bg)
                .border(1.0, p.border)
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::ClearPhotoFolder { instance_id: inst_id });
                })
                .motion(Spring::NONE)
                .child(
                    text(tr_loc(loc, "清除", "清除", "Clear"))
                        .font(TextStyle::new(11.5, 600.0))
                        .color(p.danger),
                ),
        );
    }

    let quick_dirs = row()
        .w_full()
        .gap(6.0)
        .child(quick_photo_chip("pictures", tr_loc(loc, "图片目录", "圖片目錄", "Pictures"), inst_id, p))
        .child(quick_photo_chip("desktop", tr_loc(loc, "桌面", "桌面", "Desktop"), inst_id, p))
        .child(quick_photo_chip("downloads", tr_loc(loc, "下载", "下載", "Downloads"), inst_id, p));

    let interval_row = row()
        .w_full()
        .gap(5.0)
        .child(option_chip_full("wset-ph-i30", tr_loc(loc, "30秒", "30秒", "30s"), interval == "30", inst_id, "interval_secs", "30", p))
        .child(option_chip_full("wset-ph-i180", tr_loc(loc, "3分钟", "3分鐘", "3m"), interval == "180", inst_id, "interval_secs", "180", p))
        .child(option_chip_full("wset-ph-i600", tr_loc(loc, "10分钟", "10分鐘", "10m"), interval == "600", inst_id, "interval_secs", "600", p))
        .child(option_chip_full("wset-ph-i0", tr_loc(loc, "手动", "手動", "Manual"), interval == "0", inst_id, "interval_secs", "0", p));

    col()
        .w_full()
        .gap(8.0)
        .child(text(tr_loc(loc, "本地照片目录", "本機照片目錄", "Local Photo Folder")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .min_h(32.0)
                .px(10.0)
                .py(6.0)
                .gap(7.0)
                .items_center()
                .radius(9.0)
                .fill(p.card_bg)
                .border(1.0, p.border)
                .child(icon(icon_for_sf_symbol(SfSymbol::Photo), 13.0).color(p.accent))
                .child(
                    text(dir_display)
                        .font(TextStyle::new(11.5, 520.0))
                        .color(if photo_dir.is_empty() { p.muted } else { p.pri })
                        .grow(1.0)
                        .truncate(),
                ),
        )
        .child(folder_btns)
        .child(quick_dirs)
        .child(render_text_action_bar(
            "wset-ph-dir",
            s,
            tr_loc(loc, "或粘贴照片文件夹路径…", "或貼上照片資料夾路徑…", "Or paste photo folder path…"),
            tr_loc(loc, "应用", "套用", "Apply"),
            inst_id,
            TextActionKind::SavePhotoFolder,
            p,
        ))
        .child(text(tr_loc(loc, "轮播切换周期", "輪播切換週期", "Slideshow Interval")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(interval_row)
        .child(toggle_row("wset-ph-cap-tog", tr_loc(loc, "在照片底部显示标题与日期", "在照片底部顯示標題與日期", "Show caption and date overlay"), show_caption, inst_id, "show_caption", p))
        .child(text(tr_loc(loc, "精选兜底渐变主题", "精選兜底漸層主題", "Fallback Gradient Theme")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(
            row()
                .w_full()
                .gap(5.0)
                .child(option_chip_full("wset-ph-sun", tr_loc(loc, "晚霞", "晚霞", "Sunset"), theme == "sunset", inst_id, "theme", "sunset", p))
                .child(option_chip_full("wset-ph-alp", tr_loc(loc, "雪山", "雪山", "Alpine"), theme == "alpine", inst_id, "theme", "alpine", p))
                .child(option_chip_full("wset-ph-for", tr_loc(loc, "森境", "森境", "Forest"), theme == "forest", inst_id, "theme", "forest", p))
                .child(option_chip_full("wset-ph-mid", tr_loc(loc, "极夜", "極夜", "Midnight"), theme == "midnight", inst_id, "theme", "midnight", p)),
        )
        .child(text(tr_loc(loc, "自定义首图标题", "自訂首圖標題", "Custom Photo Caption")).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(render_text_action_bar(
            "wset-ph-cap",
            s,
            tr_loc(loc, "输入回忆卡片标题…", "輸入回憶卡片標題…", "Enter photo caption…"),
            tr_loc(loc, "应用", "套用", "Apply"),
            inst_id,
            TextActionKind::SavePhotoCaption,
            p,
        ))
}

fn quick_photo_chip(kind: &str, label: &str, inst_id: u64, p: &SettingsPalette) -> El {
    let k_owned = kind.to_string();
    row()
        .key(format!("wset-ph-q-{kind}"))
        .role("button")
        .label(label)
        .grow(1.0)
        .h(25.0)
        .center()
        .radius(7.0)
        .fill(p.card_bg)
        .hover(p.hover_bg)
        .border(1.0, p.border)
        .hit()
        .on_press(move |st: &mut PopoverState| {
            emit_action(
                st,
                WidgetSettingsAction::SelectKnownPhotoDir {
                    instance_id: inst_id,
                    kind: k_owned.clone(),
                },
            );
        })
        .motion(Spring::NONE)
        .child(
            text(label)
                .font(TextStyle::new(11.0, 580.0))
                .color(p.pri),
        )
}

fn render_notes_section(
    s: &PopoverState,
    ws: &WidgetSettingsState,
    p: &SettingsPalette,
) -> El {
    let inst_id = ws.instance_id;
    let loc = p.locale;
    let title = ws
        .settings
        .get("title")
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| setting_or(ws, "folder_name", "__quick__"));
    let is_quick = title == "__quick__" || title == "快速备忘录";
    let is_work = title == "__work__" || title == "工作笔记";
    let is_idea = title == "__idea__" || title == "灵感收集";
    let font_sz = setting_or(ws, "font_size", "medium");
    let paper_tint = setting_or(ws, "paper_tint", "paper");
    let char_count = ws
        .settings
        .get("note_text")
        .map_or(0, |t| t.chars().count());
    let title_bar = render_text_action_bar(
        "wset-note-title",
        s,
        tr_loc(loc, "输入自定义便签标题…", "輸入自訂便籤標題…", "Custom notepad title…"),
        tr_loc(loc, "应用", "套用", "Apply"),
        inst_id,
        TextActionKind::SaveNoteTitle,
        p,
    );

    col()
        .w_full()
        .gap(8.0)
        .child(
            text(tr_loc(loc, "速记便签标题", "速記便籤標題", "Notepad Title"))
                .font(TextStyle::new(11.5, 650.0))
                .color(p.sec),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-nf-quick", tr_loc(loc, "快速备忘录", "快速備忘錄", "Quick Notes"), is_quick, inst_id, "title", "__quick__", p))
                .child(option_chip_full("wset-nf-work", tr_loc(loc, "工作笔记", "工作筆記", "Work Notes"), is_work, inst_id, "title", "__work__", p))
                .child(option_chip_full("wset-nf-idea", tr_loc(loc, "灵感收集", "靈感收集", "Ideas"), is_idea, inst_id, "title", "__idea__", p)),
        )
        .child(title_bar)
        .child(
            text(tr_loc(loc, "正文字号", "正文字級", "Text Size"))
                .font(TextStyle::new(11.5, 650.0))
                .color(p.sec),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-nfs-sm", tr_loc(loc, "小", "小", "Small"), font_sz == "small", inst_id, "font_size", "small", p))
                .child(option_chip_full("wset-nfs-md", tr_loc(loc, "标准", "標準", "Medium"), font_sz == "medium", inst_id, "font_size", "medium", p))
                .child(option_chip_full("wset-nfs-lg", tr_loc(loc, "大", "大", "Large"), font_sz == "large", inst_id, "font_size", "large", p)),
        )
        .child(
            text(tr_loc(loc, "便签外观纸色", "便籤外觀紙色", "Note Paper Style"))
                .font(TextStyle::new(11.5, 650.0))
                .color(p.sec),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(option_chip_full("wset-npt-paper", tr_loc(loc, "经典纸面", "經典紙面", "Paper"), paper_tint != "glass" && paper_tint != "warm", inst_id, "paper_tint", "paper", p))
                .child(option_chip_full("wset-npt-glass", tr_loc(loc, "液态玻璃", "液態玻璃", "Liquid Glass"), paper_tint == "glass", inst_id, "paper_tint", "glass", p))
                .child(option_chip_full("wset-npt-warm", tr_loc(loc, "暖黄便签", "暖黃便籤", "Warm Note"), paper_tint == "warm", inst_id, "paper_tint", "warm", p)),
        )
        .child(
            row()
                .w_full()
                .min_h(34.0)
                .px(10.0)
                .gap(8.0)
                .items_center()
                .radius(9.0)
                .fill(p.card_bg)
                .border(1.0, p.border)
                .child(
                    text(match loc {
                        crate::i18n::UiLocale::ZhCn => format!("当前已记录 {char_count} 字（点击桌面卡片可直接输入）"),
                        crate::i18n::UiLocale::ZhTw | crate::i18n::UiLocale::ZhHk => format!("目前已記錄 {char_count} 字（點擊桌面小工具可直接輸入）"),
                        crate::i18n::UiLocale::EnUs => format!("{char_count} chars (click desktop widget to type directly)"),
                    })
                    .font(TextStyle::new(11.5, 500.0))
                    .color(p.sec)
                    .grow(1.0)
                    .truncate(),
                )
                .child(
                    row()
                        .key("wset-note-clear")
                        .role("button")
                        .label(tr_loc(loc, "清空内容", "清空內容", "Clear"))
                        .h(24.0)
                        .px(10.0)
                        .center()
                        .radius(12.0)
                        .fill(p.card_bg)
                        .hover(p.hover_bg)
                        .border(1.0, p.border)
                        .hit()
                        .on_press(move |st: &mut PopoverState| {
                            emit_action(st, WidgetSettingsAction::ClearNoteText { instance_id: inst_id });
                        })
                        .motion(Spring::NONE)
                        .child(
                            text(tr_loc(loc, "清空", "清空", "Clear"))
                                .font(TextStyle::new(11.0, 620.0))
                                .color(p.danger),
                        ),
                ),
        )
}

pub(super) fn render_card_size_group(
    card_id: u64,
    ws: &WidgetSettingsState,
    label_txt: &str,
    p: &SettingsPalette,
) -> El {
    let desktop_sizes: Vec<WidgetSize> = ws
        .supported_sizes
        .iter()
        .copied()
        .filter(|sz| {
            matches!(
                sz,
                WidgetSize::Small | WidgetSize::Medium | WidgetSize::Large | WidgetSize::XLarge
            )
        })
        .collect();
    let mut r = row().w_full().gap(6.0);
    for (idx, sz) in desktop_sizes.into_iter().enumerate() {
        let active = ws.current_size == sz;
        let loc = p.locale;
        let lbl = match sz {
            WidgetSize::Small => tr_loc(loc, "小 (S)", "小 (S)", "Small (S)"),
            WidgetSize::Medium => tr_loc(loc, "中 (M)", "中 (M)", "Medium (M)"),
            WidgetSize::Large => tr_loc(loc, "大 (L)", "大 (L)", "Large (L)"),
            WidgetSize::XLarge => tr_loc(loc, "特大 (XL)", "特大 (XL)", "XL"),
            _ => continue,
        };
        r = r.child(
            row()
                .key(format!("wset-sz-{idx}"))
                .role("button")
                .label(lbl)
                .grow(1.0)
                .h(28.0)
                .center()
                .radius(8.0)
                .fill(if active { p.accent } else { p.card_bg })
                .hover(if active { p.accent } else { p.hover_bg })
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    emit_action(st, WidgetSettingsAction::SetCardSize { card_id, size: sz });
                })
                .motion(Spring::NONE)
                .child(
                    text(lbl)
                        .font(TextStyle::new(11.5, 620.0))
                        .color(if active { Color::WHITE } else { p.pri }),
                ),
        );
    }
    col()
        .w_full()
        .gap(6.0)
        .pt(4.0)
        .child(text(label_txt).font(TextStyle::new(11.5, 650.0)).color(p.sec))
        .child(r)
}
