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
