#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

//! Sandboxed `crates.io` `rune 0.14` widget runtime with bounded budgets (`250k` ops / `4 MiB` heap),
//! controlled `::host::*` APIs, non-blocking SWR HTTPS networking, hot-reload, and Dev Mode
//! diagnostics. Zero dependency on UI `vendor/rune`, `wgpu`, or `HWND`.

pub mod builtins;
pub mod compiler;
pub mod dsl;
pub mod host;
pub mod ir_decode;
pub mod manifest;
pub mod sandbox;
pub mod worker;

pub use builtins::{BuiltinWidgetSpec, builtin_widgets, find_builtin_source};
pub use compiler::{CompiledWidget, compile_widget_source};
pub use host::{
    BatteryDeviceTelemetry, HostAction, HostLogBuffer, HostTelemetrySnapshot, SwrNetService,
    WeatherCityCandidate, WidgetKvStore, WidgetLocale, detect_current_location_blocking,
    detect_current_location_for_locale, format_date_label, format_weekday_label,
    instance_kv_namespace, is_allowed_deep_link, is_ssrf_blocked_ip,
    localize_builtin_widget_meta, localize_city_name, sanitize_clipboard_summary,
    search_weather_cities, search_weather_cities_for_locale, timezone_city_coords,
};
pub use manifest::is_clipboard_preview_permitted;
pub use sandbox::{
    SandboxEvalRequest, SandboxEvalResult, WIDGET_HEAP_LIMIT_BYTES, WIDGET_OP_BUDGET,
    eval_widget_sandboxed,
};
pub use shell_widget_ir as ir;
pub use worker::{WidgetCommand, WidgetInstanceUpdate, WidgetMountSpec, WidgetRuntimeHandle};
