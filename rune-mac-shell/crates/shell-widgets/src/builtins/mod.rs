//! Eleven built-in Apple HIG widget scripts matching `macos_hig_rune.html`.

use shell_widget_ir::WidgetSize;

#[derive(Clone, Copy, Debug)]
pub struct BuiltinWidgetSpec {
    pub id: &'static str,
    pub filename: &'static str,
    pub default_size: WidgetSize,
    pub source: &'static str,
}

macro_rules! builtin {
    ($id:literal, $file:literal, $sz:ident) => {
        BuiltinWidgetSpec { id: $id, filename: $file, default_size: WidgetSize::$sz, source: include_str!($file) }
    };
}

pub const BUILTIN_WIDGETS: &[BuiltinWidgetSpec] = &[
    builtin!("clock_calendar", "clock_calendar.rn", Small),
    builtin!("weather_air", "weather_air.rn", Small),
    builtin!("batteries_devices", "batteries_devices.rn", Medium),
    builtin!("reminders_tasks", "reminders_tasks.rn", Medium),
    builtin!("system_pulse", "system_pulse.rn", Small),
    builtin!("focus_pomodoro", "focus_pomodoro.rn", Small),
    builtin!("desk_hub", "desk_hub.rn", Medium),
    builtin!("stocks_crypto", "stocks_crypto.rn", Medium),
    builtin!("photos_memories", "photos_memories.rn", Small),
    builtin!("shortcuts_quick", "shortcuts_quick.rn", Medium),
    builtin!("notes_quick", "notes_quick.rn", Medium),
];

pub fn builtin_widgets() -> &'static [BuiltinWidgetSpec] { BUILTIN_WIDGETS }

pub fn find_builtin_source(id_or_stem: &str) -> Option<&'static str> {
    let key = id_or_stem.trim().trim_end_matches(".rn");
    BUILTIN_WIDGETS.iter().find(|w| w.id == key).map(|w| w.source)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use shell_widget_ir::{WidgetNode, WidgetSize};
    use super::find_builtin_source;
    use crate::{HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest, SwrNetService, WidgetKvStore, compile_widget_source, eval_widget_sandboxed};

    #[test]
    fn notes_quick_copied_badge_expires_after_two_seconds_and_clears_on_clear() {
        let src = find_builtin_source("notes_quick").expect("notes_quick builtin");
        let logs = HostLogBuffer::new(false);
        let compiled = compile_widget_source("notes_quick.rn", "notes_quick", src, false, Some(&logs)).expect("notes_quick compiles");
        let (kv, net) = (Arc::new(WidgetKvStore::in_memory()), Arc::new(SwrNetService::new_headless()));
        let settings = Arc::new(BTreeMap::from([("note_text".into(), "待办事项".into())]));
        let run_at = |unix_secs: i64, action: Option<&str>| {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled, instance_id: 77, generation: 1, size: WidgetSize::Medium, dev_mode: false, stress_once: None,
                telemetry: Arc::new(HostTelemetrySnapshot { unix_secs, ..HostTelemetrySnapshot::default() }),
                settings: Arc::clone(&settings), kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: action,
            });
            let tree = res.tree.expect("notes_quick tree");
            let WidgetNode::NotePad { copied, .. } = tree.root.node else { panic!("expected NotePad root node"); };
            (copied, tree.next_refresh_secs)
        };
        assert_eq!(run_at(1_800_000_000, None), (false, 300));
        assert_eq!(run_at(1_800_000_000, Some("note_copy")), (true, 2));
        assert_eq!(run_at(1_800_000_001, None), (true, 1));
        assert_eq!(run_at(1_800_000_002, None), (false, 300));
        assert_eq!(run_at(1_800_000_010, Some("note_copy")), (true, 2));
        assert_eq!(run_at(1_800_000_010, Some("note_clear")), (false, 300));
    }

    #[test]
    fn desk_hub_song_title_emits_marquee_flag_across_all_sizes() {
        fn find_key<'a>(n: &'a shell_widget_ir::KeyedWidgetNode, key: &str) -> Option<&'a WidgetNode> {
            if n.key == key { return Some(&n.node); }
            match &n.node {
                WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => {
                    children.iter().find_map(|c| find_key(c, key))
                }
                WidgetNode::CardSection { child, .. } => find_key(child, key),
                _ => None,
            }
        }
        let src = find_builtin_source("desk_hub").expect("desk_hub builtin");
        let logs = HostLogBuffer::new(false);
        let compiled = compile_widget_source("desk_hub.rn", "desk_hub", src, false, Some(&logs)).expect("desk_hub compiles");
        let (kv, net, cfg) = (Arc::new(WidgetKvStore::in_memory()), Arc::new(SwrNetService::new_headless()), Arc::new(BTreeMap::new()));
        let tel = Arc::new(HostTelemetrySnapshot { media_title: "十指相扣的时候 生命线就会交错".into(), media_playing: true, ..HostTelemetrySnapshot::default() });
        for size in [WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large] {
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled, instance_id: 1, generation: 1, size, dev_mode: false, stress_once: None,
                telemetry: Arc::clone(&tel), settings: Arc::clone(&cfg), kv_store: Arc::clone(&kv), net_service: Arc::clone(&net), logs: logs.clone(), action_slot: None,
            });
            let tree = res.tree.expect("desk_hub tree");
            assert!(
                matches!(find_key(&tree.root, "ttl"), Some(WidgetNode::Text { max_lines: shell_widget_ir::TEXT_MAX_LINES_MARQUEE, bold: true, .. })),
                "expected marquee ttl in {size:?}"
            );
        }
    }
}
