use std::collections::BTreeMap;
use std::sync::Arc;

use shell_ui::UiLocale;
use shell_ui::widget_renderer::{
    DesktopWidgetCardView, DesktopWidgetsState,
};
use shell_widget_ir::{WidgetHealthState, WidgetSize};
use shell_widgets::{
    HostLogBuffer, SandboxEvalRequest, SwrNetService, WidgetKvStore, compile_widget_source,
    eval_widget_sandboxed, find_builtin_source,
};

use super::super::controller::default_item_view_with_locale;
use super::sample_scene_telemetry_for_locale;

pub(super) fn scene_desk_hub_dark(st: &mut DesktopWidgetsState) {
    populate_desk_hub_scene_state(st, true, false, UiLocale::ZhCn);
}

pub(super) fn scene_desk_hub_light(st: &mut DesktopWidgetsState) {
    populate_desk_hub_scene_state(st, false, false, UiLocale::ZhCn);
}

pub(super) fn scene_desk_hub_rt(st: &mut DesktopWidgetsState) {
    populate_desk_hub_scene_state(st, true, true, UiLocale::ZhCn);
}

pub(super) fn scene_widgets_v2_dark(st: &mut DesktopWidgetsState) {
    populate_widgets_v2_scene_state(st, true, false, UiLocale::ZhCn);
}

pub(super) fn scene_widgets_v2_light(st: &mut DesktopWidgetsState) {
    populate_widgets_v2_scene_state(st, false, false, UiLocale::ZhCn);
}

pub(super) fn scene_widgets_v2_rt(st: &mut DesktopWidgetsState) {
    populate_widgets_v2_scene_state(st, true, true, UiLocale::ZhCn);
}

struct V2CardSpec {
    card_id: u64,
    widget_id: &'static str,
    x_dip: f32,
    y_dip: f32,
    size: WidgetSize,
    settings: Vec<(&'static str, &'static str)>,
}

fn build_v2_card(
    spec: &V2CardSpec,
    locale: UiLocale,
    tel: &Arc<shell_widgets::HostTelemetrySnapshot>,
    kv: &Arc<WidgetKvStore>,
    net: &Arc<SwrNetService>,
    logs: &HostLogBuffer,
) -> Option<DesktopWidgetCardView> {
    let src = find_builtin_source(spec.widget_id)?;
    let compiled = compile_widget_source(
        spec.widget_id,
        &format!("{}.rn", spec.widget_id),
        src,
        false,
        Some(logs),
    )
    .ok()?;
    let mut settings = BTreeMap::new();
    for &(k, v) in &spec.settings {
        settings.insert(k.to_string(), v.to_string());
    }
    let mut view = default_item_view_with_locale(spec.card_id, spec.widget_id, locale);
    let res = eval_widget_sandboxed(SandboxEvalRequest {
        compiled: &compiled,
        instance_id: spec.card_id,
        generation: 1,
        size: spec.size,
        dev_mode: false,
        stress_once: None,
        telemetry: Arc::clone(tel),
        settings: Arc::new(settings),
        kv_store: Arc::clone(kv),
        net_service: Arc::clone(net),
        logs: logs.clone(),
        action_slot: None,
    });
    view.tree = res.tree;
    view.health = WidgetHealthState::Ok {
        render_us: res.render_us,
    };
    Some(DesktopWidgetCardView {
        card_id: spec.card_id,
        x_dip: spec.x_dip,
        y_dip: spec.y_dip,
        size: spec.size,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![view],
    })
}

fn populate_widgets_v2_scene_state(
    st: &mut DesktopWidgetsState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    st.dark = dark;
    st.reduce_transparency = reduce_transparency;
    st.locale = locale;
    st.desktop_focused = true;
    st.work_area = [0.0, 0.0, 980.0, 620.0];
    st.now_s = 1.0;

    let art = crate::popovers::sample_media_artwork_for_snap();
    st.set_photo_rgba(
        shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.to_string(),
        art.width,
        art.height,
        art.rgba,
    );

    let cards = std::thread::Builder::new()
        .name("widgets-v2-scene-eval".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let specs = [
                V2CardSpec {
                    card_id: 801,
                    widget_id: "weather_air",
                    x_dip: 20.0,
                    y_dip: 24.0,
                    size: WidgetSize::Large,
                    settings: vec![
                        ("location_mode", "manual"),
                        ("city", "上海"),
                        ("lat", "31.2304"),
                        ("lon", "121.4737"),
                        ("unit", "c"),
                    ],
                },
                V2CardSpec {
                    card_id: 802,
                    widget_id: "weather_air",
                    x_dip: 20.0,
                    y_dip: 384.0,
                    size: WidgetSize::Medium,
                    settings: vec![
                        ("location_mode", "manual"),
                        ("city", "北京"),
                        ("lat", "39.9042"),
                        ("lon", "116.4074"),
                        ("unit", "f"),
                    ],
                },
                V2CardSpec {
                    card_id: 803,
                    widget_id: "notes_quick",
                    x_dip: 380.0,
                    y_dip: 24.0,
                    size: WidgetSize::Large,
                    settings: vec![
                        ("title", "工作速记"),
                        ("note_text", "1. 验证同一小组件多实例完全独立\n2. 确认大号天气显示周一至周日\n3. 优化交互按钮悬停/按压手感和速记本直接输入"),
                    ],
                },
                V2CardSpec {
                    card_id: 804,
                    widget_id: "notes_quick",
                    x_dip: 380.0,
                    y_dip: 384.0,
                    size: WidgetSize::Small,
                    settings: vec![
                        ("title", "__idea__"),
                        ("paper_tint", "warm"),
                        ("note_text", "周末整理桌面\n买咖啡豆 & 胶片"),
                    ],
                },
                V2CardSpec {
                    card_id: 805,
                    widget_id: "focus_pomodoro",
                    x_dip: 560.0,
                    y_dip: 384.0,
                    size: WidgetSize::Small,
                    settings: vec![],
                },
                V2CardSpec {
                    card_id: 806,
                    widget_id: "reminders_tasks",
                    x_dip: 740.0,
                    y_dip: 24.0,
                    size: WidgetSize::Small,
                    settings: vec![],
                },
                V2CardSpec {
                    card_id: 807,
                    widget_id: "notes_quick",
                    x_dip: 740.0,
                    y_dip: 204.0,
                    size: WidgetSize::Small,
                    settings: vec![("title", "__quick__"), ("paper_tint", "glass")],
                },
                V2CardSpec {
                    card_id: 808,
                    widget_id: "desk_hub",
                    x_dip: 740.0,
                    y_dip: 384.0,
                    size: WidgetSize::Small,
                    settings: vec![],
                },
            ];
            let kv = Arc::new(WidgetKvStore::in_memory());
            let net = Arc::new(SwrNetService::new_headless());
            let mut base_tel = sample_scene_telemetry_for_locale(locale);
            base_tel.weekday_sun0 = 1;
            base_tel.dark_mode = dark;
            base_tel.reduce_transparency = reduce_transparency;
            let tel = Arc::new(base_tel);
            let logs = HostLogBuffer::new(false);
            specs
                .iter()
                .filter_map(|sp| build_v2_card(sp, locale, &tel, &kv, &net, &logs))
                .collect::<Vec<_>>()
        })
        .ok()
        .and_then(|jh| jh.join().ok())
        .unwrap_or_default();
    st.sync_cards_preserving_motion(cards);
}

fn populate_desk_hub_scene_state(
    st: &mut DesktopWidgetsState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    st.dark = dark;
    st.reduce_transparency = reduce_transparency;
    st.locale = locale;
    st.desktop_focused = true;
    st.work_area = [0.0, 0.0, 800.0, 440.0];
    st.now_s = 1.0;

    let art = crate::popovers::sample_media_artwork_for_snap();
    st.set_photo_rgba(
        shell_widget_ir::MEDIA_ARTWORK_PHOTO_KEY.to_string(),
        art.width,
        art.height,
        art.rgba,
    );

    let cards = std::thread::Builder::new()
        .name("desk-hub-scene-eval".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let specs = [
                (1_u64, 701_u64, 24.0_f32, 44.0_f32, WidgetSize::Small),
                (2_u64, 702_u64, 24.0_f32, 224.0_f32, WidgetSize::Medium),
                (3_u64, 703_u64, 388.0_f32, 44.0_f32, WidgetSize::Large),
            ];
            let kv = Arc::new(WidgetKvStore::in_memory());
            let net = Arc::new(SwrNetService::new_headless());
            let mut base_tel = sample_scene_telemetry_for_locale(locale);
            base_tel.dark_mode = dark;
            base_tel.reduce_transparency = reduce_transparency;
            let tel = Arc::new(base_tel);
            let log_buf = HostLogBuffer::new(false);
            let Some(src) = find_builtin_source("desk_hub") else {
                return Vec::new();
            };
            let Ok(compiled) =
                compile_widget_source("desk_hub", "desk_hub.rn", src, false, Some(&log_buf))
            else {
                return Vec::new();
            };
            specs
                .into_iter()
                .map(|(card_id, inst_id, x_dip, y_dip, size)| {
                    let mut view = default_item_view_with_locale(inst_id, "desk_hub", locale);
                    let res = eval_widget_sandboxed(SandboxEvalRequest {
                        compiled: &compiled,
                        instance_id: inst_id,
                        generation: 1,
                        size,
                        dev_mode: false,
                        stress_once: None,
                        telemetry: Arc::clone(&tel),
                        settings: Arc::new(BTreeMap::new()),
                        kv_store: Arc::clone(&kv),
                        net_service: Arc::clone(&net),
                        logs: log_buf.clone(),
                        action_slot: None,
                    });
                    view.tree = res.tree;
                    view.health = WidgetHealthState::Ok {
                        render_us: res.render_us,
                    };
                    DesktopWidgetCardView {
                        card_id,
                        x_dip,
                        y_dip,
                        size,
                        mode_override: None,
                        smart_rotate_enabled: false,
                        active_index: 0,
                        entries: vec![view],
                    }
                })
                .collect()
        })
        .ok()
        .and_then(|jh| jh.join().ok())
        .unwrap_or_default();
    st.cards = cards;
}
