use std::collections::BTreeMap;
use std::sync::Arc;

use shell_ui::UiLocale;
use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetsState};
use shell_widget_ir::WidgetSize;

use super::{SceneEvalEnv, eval_scene_entry, spawn_eval_thread};

pub(super) fn scene_desk_hub_dark(st: &mut DesktopWidgetsState) { populate_desk_hub_scene_state(st, true, false, UiLocale::ZhCn); }
pub(super) fn scene_desk_hub_light(st: &mut DesktopWidgetsState) { populate_desk_hub_scene_state(st, false, false, UiLocale::ZhCn); }
pub(super) fn scene_desk_hub_rt(st: &mut DesktopWidgetsState) { populate_desk_hub_scene_state(st, true, true, UiLocale::ZhCn); }
pub(super) fn scene_widgets_v2_dark(st: &mut DesktopWidgetsState) { populate_widgets_v2_scene_state(st, true, false, UiLocale::ZhCn); }
pub(super) fn scene_widgets_v2_light(st: &mut DesktopWidgetsState) { populate_widgets_v2_scene_state(st, false, false, UiLocale::ZhCn); }
pub(super) fn scene_widgets_v2_rt(st: &mut DesktopWidgetsState) { populate_widgets_v2_scene_state(st, true, true, UiLocale::ZhCn); }

fn init_scene_canvas(st: &mut DesktopWidgetsState, work_area: [f32; 4], dark: bool, reduce_transparency: bool, locale: UiLocale) {
    (st.dark, st.reduce_transparency, st.locale, st.desktop_focused, st.work_area, st.now_s) = (dark, reduce_transparency, locale, true, work_area, 1.0);
    let art = crate::popovers::sample_media_artwork_for_snap();
    st.set_photo_rgba(shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.into(), art.width, art.height, art.rgba);
}

struct SceneCardSpec { id: u64, wid: &'static str, x: f32, y: f32, size: WidgetSize, settings: &'static [(&'static str, &'static str)] }

fn eval_scene_cards(name: &str, specs: Vec<SceneCardSpec>, dark: bool, rt: bool, locale: UiLocale, monday: bool) -> Vec<DesktopWidgetCardView> {
    spawn_eval_thread(name, move || {
        let env = SceneEvalEnv::new(locale, dark, rt, monday);
        specs.into_iter().map(|sp| {
            let settings: BTreeMap<String, String> = sp.settings.iter().map(|&(k, v)| (k.into(), v.into())).collect();
            let view = eval_scene_entry(sp.wid, sp.id, sp.size, false, Arc::new(settings), &env);
            DesktopWidgetCardView { card_id: sp.id, x_dip: sp.x, y_dip: sp.y, size: sp.size, mode_override: None, smart_rotate_enabled: false, active_index: 0, entries: vec![view] }
        }).collect()
    }).unwrap_or_default()
}

fn populate_widgets_v2_scene_state(st: &mut DesktopWidgetsState, dark: bool, rt: bool, locale: UiLocale) {
    init_scene_canvas(st, [0.0, 0.0, 980.0, 620.0], dark, rt, locale);
    let specs = vec![
        SceneCardSpec { id: 801, wid: "weather_air", x: 20.0, y: 24.0, size: WidgetSize::Large, settings: &[("location_mode", "manual"), ("city", "上海"), ("lat", "31.2304"), ("lon", "121.4737"), ("unit", "c")] },
        SceneCardSpec { id: 802, wid: "weather_air", x: 20.0, y: 384.0, size: WidgetSize::Medium, settings: &[("location_mode", "manual"), ("city", "北京"), ("lat", "39.9042"), ("lon", "116.4074"), ("unit", "f")] },
        SceneCardSpec { id: 803, wid: "notes_quick", x: 380.0, y: 24.0, size: WidgetSize::Large, settings: &[("title", "工作速记"), ("note_text", "1. 验证同一小组件多实例完全独立\n2. 确认大号天气显示周一至周日\n3. 优化交互按钮悬停/按压手感和速记本直接输入")] },
        SceneCardSpec { id: 804, wid: "notes_quick", x: 380.0, y: 384.0, size: WidgetSize::Small, settings: &[("title", "__idea__"), ("paper_tint", "warm"), ("note_text", "周末整理桌面\n买咖啡豆 & 胶片")] },
        SceneCardSpec { id: 805, wid: "focus_pomodoro", x: 560.0, y: 384.0, size: WidgetSize::Small, settings: &[] },
        SceneCardSpec { id: 806, wid: "reminders_tasks", x: 740.0, y: 24.0, size: WidgetSize::Small, settings: &[] },
        SceneCardSpec { id: 807, wid: "notes_quick", x: 740.0, y: 204.0, size: WidgetSize::Small, settings: &[("title", "__quick__"), ("paper_tint", "glass")] },
        SceneCardSpec { id: 808, wid: "desk_hub", x: 740.0, y: 384.0, size: WidgetSize::Small, settings: &[] },
    ];
    let cards = eval_scene_cards("widgets-v2-scene-eval", specs, dark, rt, locale, true);
    st.sync_cards_preserving_motion(cards);
}

fn populate_desk_hub_scene_state(st: &mut DesktopWidgetsState, dark: bool, rt: bool, locale: UiLocale) {
    init_scene_canvas(st, [0.0, 0.0, 800.0, 592.0], dark, rt, locale);
    let specs = vec![
        SceneCardSpec { id: 701, wid: "desk_hub", x: 24.0, y: 44.0, size: WidgetSize::Small, settings: &[] },
        SceneCardSpec { id: 702, wid: "desk_hub", x: 24.0, y: 224.0, size: WidgetSize::Medium, settings: &[] },
        SceneCardSpec { id: 703, wid: "desk_hub", x: 388.0, y: 44.0, size: WidgetSize::Large, settings: &[] },
    ];
    let mut cards = eval_scene_cards("desk-hub-scene-eval", specs, dark, rt, locale, false);
    let long_cards = spawn_eval_thread("desk-hub-long-eval", move || {
        let mut env = SceneEvalEnv::new(locale, dark, rt, false);
        let mut tel = (*env.tel).clone();
        tel.media_title = "十指相扣的时候 生命线就会交错".into();
        tel.media_artist = "Morninag".into();
        tel.media_position_secs = 34;
        tel.media_duration_secs = 203;
        tel.media_progress_01 = 34.0 / 203.0;
        env.tel = Arc::new(tel);
        [(704, 24.0, 404.0, WidgetSize::Medium), (705, 388.0, 404.0, WidgetSize::Small)].into_iter().map(|(id, x, y, size)| {
            let view = eval_scene_entry("desk_hub", id, size, false, Arc::new(BTreeMap::new()), &env);
            DesktopWidgetCardView { card_id: id, x_dip: x, y_dip: y, size, mode_override: None, smart_rotate_enabled: false, active_index: 0, entries: vec![view] }
        }).collect::<Vec<_>>()
    }).unwrap_or_default();
    cards.extend(long_cards);
    st.cards = cards;
}
