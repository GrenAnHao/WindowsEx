//! Sandboxed `::host::*` capability modules exposed cleanly to widget scripts.

pub mod actions;
pub mod clipboard;
pub mod compute;
pub mod config;
pub mod context;
pub mod i18n;
pub mod log;
pub mod net;
pub mod photos;
pub mod storage;
pub mod telemetry;
pub mod weather;
mod weather_cities;
mod weather_geo;

pub use actions::{HostAction, install_action_modules, is_allowed_deep_link};
pub use clipboard::{install_clipboard_module, sanitize_clipboard_summary};
pub use compute::install_compute_module;
pub use config::install_config_module;
pub use context::{ExecCtxGuard, HostExecContext, read_bits, with_exec_ctx};
pub use i18n::{
    WidgetLocale, days_in_month_gregorian, format_date_label, format_unix_date_local,
    format_weekday_label, install_i18n_module, localize_builtin_widget_meta,
    weekday_sun0_gregorian,
};
pub use log::{HostLogBuffer, install_log_and_noop_io_modules};
pub use net::{SwrNetService, install_net_module, is_ssrf_blocked_ip};
pub use photos::install_photos_module;
pub use storage::{WidgetKvStore, install_storage_module, instance_kv_namespace};
pub use telemetry::{
    BatteryDeviceTelemetry, HostTelemetrySnapshot, install_telemetry_modules,
};
pub use weather::install_weather_module;
pub use weather_cities::localize_city_name;
pub use weather_geo::{
    WeatherCityCandidate, detect_current_location_blocking, detect_current_location_for_locale,
    search_weather_cities, search_weather_cities_for_locale, timezone_city_coords,
};
