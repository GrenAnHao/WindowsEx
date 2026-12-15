//! Eleven built-in Apple HIG widget scripts matching `macos_hig_rune.html`.

use shell_widget_ir::WidgetSize;

/// Descriptor for a bundled first-party `.rn` widget template.
#[derive(Clone, Copy, Debug)]
pub struct BuiltinWidgetSpec {
    pub id: &'static str,
    pub filename: &'static str,
    pub default_size: WidgetSize,
    pub source: &'static str,
}

/// Complete catalog of 11 built-in widget scripts.
pub const BUILTIN_WIDGETS: &[BuiltinWidgetSpec] = &[
    BuiltinWidgetSpec {
        id: "clock_calendar",
        filename: "clock_calendar.rn",
        default_size: WidgetSize::Small,
        source: include_str!("clock_calendar.rn"),
    },
    BuiltinWidgetSpec {
        id: "weather_air",
        filename: "weather_air.rn",
        default_size: WidgetSize::Small,
        source: include_str!("weather_air.rn"),
    },
    BuiltinWidgetSpec {
        id: "batteries_devices",
        filename: "batteries_devices.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("batteries_devices.rn"),
    },
    BuiltinWidgetSpec {
        id: "reminders_tasks",
        filename: "reminders_tasks.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("reminders_tasks.rn"),
    },
    BuiltinWidgetSpec {
        id: "system_pulse",
        filename: "system_pulse.rn",
        default_size: WidgetSize::Small,
        source: include_str!("system_pulse.rn"),
    },
    BuiltinWidgetSpec {
        id: "focus_pomodoro",
        filename: "focus_pomodoro.rn",
        default_size: WidgetSize::Small,
        source: include_str!("focus_pomodoro.rn"),
    },
    BuiltinWidgetSpec {
        id: "desk_hub",
        filename: "desk_hub.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("desk_hub.rn"),
    },
    BuiltinWidgetSpec {
        id: "stocks_crypto",
        filename: "stocks_crypto.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("stocks_crypto.rn"),
    },
    BuiltinWidgetSpec {
        id: "photos_memories",
        filename: "photos_memories.rn",
        default_size: WidgetSize::Small,
        source: include_str!("photos_memories.rn"),
    },
    BuiltinWidgetSpec {
        id: "shortcuts_quick",
        filename: "shortcuts_quick.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("shortcuts_quick.rn"),
    },
    BuiltinWidgetSpec {
        id: "notes_quick",
        filename: "notes_quick.rn",
        default_size: WidgetSize::Medium,
        source: include_str!("notes_quick.rn"),
    },
];

/// Returns all bundled built-in widget specifications.
pub fn builtin_widgets() -> &'static [BuiltinWidgetSpec] {
    BUILTIN_WIDGETS
}

/// Looks up bundled script source by widget ID or `.rn` stem.
pub fn find_builtin_source(id_or_stem: &str) -> Option<&'static str> {
    let key = id_or_stem.trim().trim_end_matches(".rn");
    BUILTIN_WIDGETS
        .iter()
        .find(|w| w.id == key)
        .map(|w| w.source)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use shell_widget_ir::{WidgetNode, WidgetSize};

    use super::find_builtin_source;
    use crate::{
        HostLogBuffer, HostTelemetrySnapshot, SandboxEvalRequest, SwrNetService, WidgetKvStore,
        compile_widget_source, eval_widget_sandboxed,
    };

    #[test]
    fn notes_quick_copied_badge_expires_after_two_seconds_and_clears_on_clear() {
        let src = find_builtin_source("notes_quick").expect("notes_quick builtin");
        let logs = HostLogBuffer::new(false);
        let compiled =
            compile_widget_source("notes_quick.rn", "notes_quick", src, false, Some(&logs))
                .expect("notes_quick compiles");
        let kv = Arc::new(WidgetKvStore::in_memory());
        let net = Arc::new(SwrNetService::new_headless());
        let mut settings = BTreeMap::new();
        settings.insert("note_text".to_string(), "待办事项".to_string());
        let settings = Arc::new(settings);

        let run_at = |unix_secs: i64, action: Option<&str>| {
            let tel = Arc::new(HostTelemetrySnapshot {
                unix_secs,
                ..HostTelemetrySnapshot::default()
            });
            let res = eval_widget_sandboxed(SandboxEvalRequest {
                compiled: &compiled,
                instance_id: 77,
                generation: 1,
                size: WidgetSize::Medium,
                dev_mode: false,
                stress_once: None,
                telemetry: tel,
                settings: Arc::clone(&settings),
                kv_store: Arc::clone(&kv),
                net_service: Arc::clone(&net),
                logs: logs.clone(),
                action_slot: action,
            });
            let tree = res.tree.expect("notes_quick tree");
            let WidgetNode::NotePad { copied, .. } = tree.root.node else {
                panic!("expected NotePad root node");
            };
            (copied, tree.next_refresh_secs)
        };

        assert_eq!(run_at(1_800_000_000, None), (false, 300));
        assert_eq!(run_at(1_800_000_000, Some("note_copy")), (true, 2));
        assert_eq!(run_at(1_800_000_001, None), (true, 1));
        assert_eq!(run_at(1_800_000_002, None), (false, 300));

        assert_eq!(run_at(1_800_000_010, Some("note_copy")), (true, 2));
        assert_eq!(run_at(1_800_000_010, Some("note_clear")), (false, 300));
    }
}
