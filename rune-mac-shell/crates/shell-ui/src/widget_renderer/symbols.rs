//! Complete vector `SfSymbol` 24x24 SVG icon catalog for desktop widgets, Gallery, Stack
//! Editor, and Dev Inspector (strictly zero Emoji or PUA glyphs).

use rune::Icon;
use shell_widget_ir::SfSymbol;

/// Returns the static vector [`rune::Icon`] matching `sym`.
pub fn icon_for_sf_symbol(sym: SfSymbol) -> &'static Icon {
    match sym {
        SfSymbol::SunMax => &ICON_SUN_MAX,
        SfSymbol::CloudSun => &ICON_CLOUD_SUN,
        SfSymbol::CloudRain => &ICON_CLOUD_RAIN,
        SfSymbol::CloudBolt => &ICON_CLOUD_BOLT,
        SfSymbol::Cloud => &ICON_CLOUD,
        SfSymbol::Snow => &ICON_SNOW,
        SfSymbol::Wind => &ICON_WIND,
        SfSymbol::Thermometer => &ICON_THERMOMETER,
        SfSymbol::Humidity => &ICON_HUMIDITY,
        SfSymbol::MapPin => &ICON_MAP_PIN,
        SfSymbol::Gear => &ICON_GEAR,
        SfSymbol::Battery100 => &ICON_BATTERY_100,
        SfSymbol::BatteryBolt => &ICON_BATTERY_BOLT,
        SfSymbol::Laptop => &ICON_LAPTOP,
        SfSymbol::Iphone => &ICON_IPHONE,
        SfSymbol::Airpods => &ICON_AIRPODS,
        SfSymbol::Watch => &ICON_WATCH,
        SfSymbol::Mouse => &ICON_MOUSE,
        SfSymbol::Keyboard => &ICON_KEYBOARD,
        SfSymbol::Trackpad => &ICON_TRACKPAD,
        SfSymbol::Gamepad => &ICON_GAMEPAD,
        SfSymbol::Calendar => &ICON_CALENDAR,
        SfSymbol::Clock => &ICON_CLOCK,
        SfSymbol::CheckCircle => &ICON_CHECK_CIRCLE,
        SfSymbol::Circle => &ICON_CIRCLE,
        SfSymbol::ListBullet => &ICON_LIST_BULLET,
        SfSymbol::Flame => &ICON_FLAME,
        SfSymbol::Cpu => &ICON_CPU,
        SfSymbol::Memorychip => &ICON_MEMORYCHIP,
        SfSymbol::Network => &ICON_NETWORK,
        SfSymbol::MusicNote => &ICON_MUSIC_NOTE,
        SfSymbol::Play => &ICON_PLAY,
        SfSymbol::Pause => &ICON_PAUSE,
        SfSymbol::Forward => &ICON_FORWARD,
        SfSymbol::Backward => &ICON_BACKWARD,
        SfSymbol::SpeakerWave => &ICON_SPEAKER_WAVE,
        SfSymbol::VolumeMute => &ICON_VOLUME_MUTE,
        SfSymbol::ChartLineUp => &ICON_CHART_LINE_UP,
        SfSymbol::ChartLineDown => &ICON_CHART_LINE_DOWN,
        SfSymbol::Photo => &ICON_PHOTO,
        SfSymbol::Bolt => &ICON_BOLT,
        SfSymbol::Clipboard => &ICON_CLIPBOARD,
        SfSymbol::Folder => &ICON_FOLDER,
        SfSymbol::NoteText => &ICON_NOTE_TEXT,
        SfSymbol::Terminal => &ICON_TERMINAL,
        SfSymbol::Lock => &ICON_LOCK,
        SfSymbol::Moon => &ICON_MOON,
        SfSymbol::Timer => &ICON_TIMER,
        SfSymbol::Sparkles => &ICON_SPARKLES,
        SfSymbol::Layers => &ICON_LAYERS,
        SfSymbol::Plus => &ICON_PLUS,
        SfSymbol::Minus => &ICON_MINUS,
        SfSymbol::Bars3 => &ICON_BARS3,
        SfSymbol::Sliders => &ICON_SLIDERS,
        SfSymbol::ExclamationTriangle => &ICON_EXCLAMATION_TRIANGLE,
        SfSymbol::Bug => &ICON_BUG,
        SfSymbol::Refresh => &ICON_REFRESH,
        SfSymbol::Wrench => &ICON_WRENCH,
        SfSymbol::ExternalLink => &ICON_EXTERNAL_LINK,
        SfSymbol::ChevronUp => &ICON_CHEVRON_UP,
        SfSymbol::ChevronDown => &ICON_CHEVRON_DOWN,
        SfSymbol::Eye => &ICON_EYE,
        SfSymbol::Trash => &ICON_TRASH,
        SfSymbol::Search => &ICON_SEARCH,
        SfSymbol::Checkmark => &ICON_CHECKMARK,
        SfSymbol::Pin => &ICON_PIN,
        SfSymbol::Home => &ICON_HOME,
        SfSymbol::Globe => &ICON_GLOBE,
    }
}

macro_rules! sf_icon {
    ($name:ident, $id:literal, $body:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: $body,
        };
    };
}

sf_icon!(ICON_SUN_MAX, "sf-sun-max", r#"<circle cx="12" cy="12" r="4.5" fill="currentColor"/><path d="M12 2.5v2.5M12 19v2.5M4.93 4.93l1.77 1.77M17.3 17.3l1.77 1.77M2.5 12H5M19 12h2.5M4.93 19.07l1.77-1.77M17.3 6.7l1.77-1.77" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#);
sf_icon!(ICON_CLOUD_SUN, "sf-cloud-sun", r#"<circle cx="9" cy="9" r="3.4" fill="currentColor"/><path d="M9 3.2v1.3M4.8 5.2l.9.9M3.5 9.2h1.3M14.5 17.8H8.2a3.6 3.6 0 0 1-.4-7.18 4.4 4.4 0 0 1 8.43 1.05 2.9 2.9 0 0 1-.73 6.13z" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linecap="round"/>"#);
sf_icon!(ICON_CLOUD_RAIN, "sf-cloud-rain", r#"<path d="M7.5 15.5h9a3.5 3.5 0 0 0 .5-6.96A4.7 4.7 0 0 0 8.1 7.1 3.7 3.7 0 0 0 7.5 15.5z" fill="currentColor"/><path d="M8.5 18l-1 3M12.5 18l-1 3M16.5 18l-1 3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_CLOUD_BOLT, "sf-cloud-bolt", r#"<path d="M7.5 15h9a3.5 3.5 0 0 0 .5-6.96A4.7 4.7 0 0 0 8.1 6.6 3.7 3.7 0 0 0 7.5 15z" fill="currentColor"/><path d="M12.8 15.2l-2.4 3.4h2l-.8 3.2 2.8-3.8h-2l.4-2.8z" fill="currentColor"/>"#);
sf_icon!(ICON_MAP_PIN, "sf-map-pin", r#"<path d="M12 3a6 6 0 0 0-6 6c0 4.5 6 11.5 6 11.5s6-7 6-11.5a6 6 0 0 0-6-6z" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="9" r="2.2" fill="currentColor"/>"#);
sf_icon!(ICON_GEAR, "sf-gear", r#"<circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 3.2v2.2M12 18.6v2.2M3.2 12h2.2M18.6 12h2.2M5.8 5.8l1.6 1.6M16.6 16.6l1.6 1.6M18.2 5.8l-1.6 1.6M7.4 16.6l-1.6 1.6" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="12" cy="12" r="6.2" fill="none" stroke="currentColor" stroke-width="1.6"/>"#);
sf_icon!(ICON_CLOUD, "sf-cloud", r#"<path d="M7 18h10a4 4 0 0 0 .6-7.95A5.5 5.5 0 0 0 6.8 8.3 4.5 4.5 0 0 0 7 18z" fill="currentColor"/>"#);
sf_icon!(ICON_SNOW, "sf-snow", r#"<path d="M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_WIND, "sf-wind", r#"<path d="M3 9h12a2.5 2.5 0 1 0-2.5-2.5M3 13.5h15a2.5 2.5 0 1 1-2.5 2.5M3 17.5h8" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_THERMOMETER, "sf-thermometer", r#"<path d="M14 14.76V5a2 2 0 1 0-4 0v9.76a4 4 0 1 0 4 0z" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="17.5" r="2" fill="currentColor"/>"#);
sf_icon!(ICON_HUMIDITY, "sf-humidity", r#"<path d="M12 3.2S6 10.2 6 14.5a6 6 0 0 0 12 0C18 10.2 12 3.2 12 3.2z" fill="currentColor"/>"#);
sf_icon!(ICON_BATTERY_100, "sf-battery-100", r#"<rect x="2.5" y="7" width="16.5" height="10" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.7"/><rect x="4.6" y="9.1" width="12.3" height="5.8" rx="1" fill="currentColor"/><path d="M20.5 10.2v3.6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_BATTERY_BOLT, "sf-battery-bolt", r#"<rect x="2.5" y="7" width="16.5" height="10" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M11.6 8.6L8.8 12.3h2.3l-.7 3.1 2.8-3.7h-2.3l.7-3.1z" fill="currentColor"/><path d="M20.5 10.2v3.6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_LAPTOP, "sf-laptop", r#"<rect x="4.5" y="5" width="15" height="10.5" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M2.5 18h19" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
sf_icon!(ICON_IPHONE, "sf-iphone", r#"<rect x="7" y="3" width="10" height="18" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M10.5 6h3M11 18.2h2" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
sf_icon!(ICON_AIRPODS, "sf-airpods", r#"<path d="M7.5 6a3 3 0 0 1 3 3v7.5a1.5 1.5 0 0 1-3 0V12a3 3 0 0 1 0-6zM16.5 6a3 3 0 0 0-3 3v7.5a1.5 1.5 0 0 0 3 0V12a3 3 0 0 0 0-6z" fill="none" stroke="currentColor" stroke-width="1.7"/>"#);
sf_icon!(ICON_WATCH, "sf-watch", r#"<rect x="6.5" y="6" width="11" height="12" rx="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M9 3h6M9 21h6M12 9.5v3l2 1" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" fill="none"/>"#);
sf_icon!(ICON_MOUSE, "sf-mouse", r#"<rect x="7" y="3.5" width="10" height="17" rx="5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 7v3.2" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_KEYBOARD, "sf-keyboard", r#"<rect x="2.5" y="6" width="19" height="12" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M6 9.5h1.6M9.6 9.5h1.6M13.2 9.5h1.6M16.8 9.5h1.2M6 12.3h1.6M9.6 12.3h1.6M13.2 12.3h1.6M16.8 12.3h1.2M8.2 15h7.6" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#);
sf_icon!(ICON_TRACKPAD, "sf-trackpad", r#"<rect x="3.5" y="5" width="17" height="14" rx="2.6" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 15.2h17M12 15.2v3.8" stroke="currentColor" stroke-width="1.4"/>"#);
sf_icon!(ICON_GAMEPAD, "sf-gamepad", r#"<rect x="3.5" y="7" width="17" height="10" rx="4.5" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M8 10v4M6 12h4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="15.2" cy="11" r="1" fill="currentColor"/><circle cx="17.2" cy="13" r="1" fill="currentColor"/>"#);
sf_icon!(ICON_CALENDAR, "sf-calendar", r#"<rect x="3.5" y="4.5" width="17" height="16" rx="2.8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M3.5 9.5h17M8 3v3M16 3v3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_CLOCK, "sf-clock", r#"<circle cx="12" cy="12" r="8.8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 7v5.2l3.4 2" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/>"#);
sf_icon!(ICON_CHECK_CIRCLE, "sf-check-circle", r#"<circle cx="12" cy="12" r="8.8" fill="none" stroke="currentColor" stroke-width="1.85"/><path d="M8.2 12.3l2.5 2.5 5.1-5.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_CIRCLE, "sf-circle", r#"<circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
sf_icon!(ICON_LIST_BULLET, "sf-list-bullet", r#"<circle cx="5" cy="7" r="1.4" fill="currentColor"/><circle cx="5" cy="12" r="1.4" fill="currentColor"/><circle cx="5" cy="17" r="1.4" fill="currentColor"/><path d="M9 7h11M9 12h11M9 17h11" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#);
sf_icon!(ICON_FLAME, "sf-flame", r#"<path d="M12.6 3c.6 3-1.4 4.8-2.4 6.5-.9 1.6-.6 3.5.7 4.4.8-1.4 2.1-2.5 2.1-4.3 2.5 1.7 3.8 4.4 3.4 7a5.5 5.5 0 1 1-10.7-2.1c.6-2.5 3-4.6 6.9-11.5z" fill="currentColor"/>"#);
sf_icon!(ICON_CPU, "sf-cpu", r#"<rect x="6" y="6" width="12" height="12" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.8"/><rect x="9.5" y="9.5" width="5" height="5" rx="0.8" fill="currentColor"/><path d="M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#);
sf_icon!(ICON_MEMORYCHIP, "sf-memorychip", r#"<rect x="4" y="7" width="16" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8 10v4M12 10v4M16 10v4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_NETWORK, "sf-network", r#"<path d="M4.2 9.5a11.5 11.5 0 0 1 15.6 0M7.2 13a7.2 7.2 0 0 1 9.6 0M10.2 16.5a2.8 2.8 0 0 1 3.6 0" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="12" cy="19.2" r="1.3" fill="currentColor"/>"#);
sf_icon!(ICON_MUSIC_NOTE, "sf-music-note", r#"<path d="M10 17.2V6.2l9-2v11" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/><circle cx="7.6" cy="17.6" r="2.4" fill="currentColor"/><circle cx="16.6" cy="15.6" r="2.4" fill="currentColor"/>"#);
sf_icon!(ICON_PLAY, "sf-play", r#"<path d="M7.5 5.2l11 6.8-11 6.8z" fill="currentColor"/>"#);
sf_icon!(ICON_PAUSE, "sf-pause", r#"<rect x="6.5" y="5" width="3.8" height="14" rx="1.2" fill="currentColor"/><rect x="13.7" y="5" width="3.8" height="14" rx="1.2" fill="currentColor"/>"#);
sf_icon!(ICON_FORWARD, "sf-forward", r#"<path d="M4.5 6l7.5 6-7.5 6V6zm8.2 0l7.5 6-7.5 6V6z" fill="currentColor"/>"#);
sf_icon!(ICON_BACKWARD, "sf-backward", r#"<path d="M19.5 6L12 12l7.5 6V6zm-8.2 0L3.8 12l7.5 6V6z" fill="currentColor"/>"#);
sf_icon!(ICON_SPEAKER_WAVE, "sf-speaker-wave", r#"<path d="M4 9.5h3.8L12.5 5.5v13l-4.7-4H4z" fill="currentColor"/><path d="M15.8 8.8a4.8 4.8 0 0 1 0 6.4M18.3 6.5a8 8 0 0 1 0 11" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_VOLUME_MUTE, "sf-volume-mute", r#"<path d="M4 9.5h3.8L12.5 5.5v13l-4.7-4H4z" fill="currentColor"/><path d="M16 9l5 6M21 9l-5 6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_CHART_LINE_UP, "sf-chart-up", r#"<path d="M3.5 17.5l5.5-5.5 4 3.5 7.2-8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M16 7.5h4.2v4.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
sf_icon!(ICON_CHART_LINE_DOWN, "sf-chart-down", r#"<path d="M3.5 7l5.5 5.5 4-3.5 7.2 8" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M16 17h4.2v-4.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
sf_icon!(ICON_PHOTO, "sf-photo", r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="8.5" cy="9" r="1.5" fill="currentColor"/><path d="M4.8 17.5l4.4-4.6 3.1 3.1 2.5-2.6 4.4 4.1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_BOLT, "sf-bolt", r#"<path d="M13.5 2.5L5.5 13h5.6l-1.3 8.5 8.7-10.8h-5.6z" fill="currentColor"/>"#);
sf_icon!(ICON_CLIPBOARD, "sf-clipboard", r#"<rect x="6" y="5" width="12" height="15.5" rx="2" fill="none" stroke="currentColor" stroke-width="1.8"/><rect x="9" y="3" width="6" height="3.2" rx="1" fill="currentColor"/><path d="M9 10.5h6M9 14.5h4" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#);
sf_icon!(ICON_FOLDER, "sf-folder", r#"<path d="M2.5 7.2A2.4 2.4 0 0 1 4.9 4.8h4.1c.6 0 1.2.26 1.6.72l1.2 1.28h7.3a2.4 2.4 0 0 1 2.4 2.4v8.4a2.4 2.4 0 0 1-2.4 2.4H4.9a2.4 2.4 0 0 1-2.4-2.4V7.2z" fill="currentColor"/>"#);
sf_icon!(ICON_NOTE_TEXT, "sf-note-text", r#"<rect x="4.5" y="3.5" width="15" height="17" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M4.5 8h15M8 12h8M8 15.5h5.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#);
sf_icon!(ICON_TERMINAL, "sf-terminal", r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M7.5 9.2l3.2 2.8-3.2 2.8M12 14.8h4.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/>"#);
sf_icon!(ICON_LOCK, "sf-lock", r#"<rect x="5.5" y="10.5" width="13" height="9.5" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8.5 10.5V7.8a3.5 3.5 0 0 1 7 0v2.7" fill="none" stroke="currentColor" stroke-width="1.8"/>"#);
sf_icon!(ICON_MOON, "sf-moon", r#"<path d="M11.2 3.8a8.2 8.2 0 1 0 9 9 6.6 6.6 0 0 1-9-9z" fill="currentColor"/>"#);
sf_icon!(ICON_TIMER, "sf-timer", r#"<circle cx="12" cy="13" r="7.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M9.5 3h5M12 13l3-3M17.5 6.8l1.2-1.2" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/>"#);
sf_icon!(ICON_SPARKLES, "sf-sparkles", r#"<path d="M12 3l1.6 4.8L18.4 9.5l-4.8 1.6L12 16l-1.6-4.9L5.6 9.5l4.8-1.7z" fill="currentColor"/><circle cx="18.2" cy="17.6" r="1.6" fill="currentColor"/>"#);
sf_icon!(ICON_LAYERS, "sf-layers", r#"<path d="M12 3.5L3.8 8 12 12.5 20.2 8z" fill="currentColor"/><path d="M4.2 12.5L12 16.8l7.8-4.3M4.2 16.5L12 20.8l7.8-4.3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_PLUS, "sf-plus", r#"<path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
sf_icon!(ICON_MINUS, "sf-minus", r#"<path d="M5.5 12h13" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/>"#);
sf_icon!(ICON_BARS3, "sf-bars3", r#"<path d="M5 7.5h14M5 12h14M5 16.5h14" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#);
sf_icon!(ICON_SLIDERS, "sf-sliders", r#"<path d="M4 7h16M4 12h16M4 17h16" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="9" cy="7" r="2" fill="currentColor"/><circle cx="15" cy="12" r="2" fill="currentColor"/><circle cx="10" cy="17" r="2" fill="currentColor"/>"#);
sf_icon!(ICON_EXCLAMATION_TRIANGLE, "sf-exclamation-triangle", r#"<path d="M12 3.8L2.8 19.5h18.4z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><path d="M12 9.5v4.5" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="12" cy="16.8" r="1.1" fill="currentColor"/>"#);
sf_icon!(ICON_BUG, "sf-bug", r#"<ellipse cx="12" cy="13" rx="4.5" ry="5.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M9.5 6.5l2.5 2 2.5-2M5 11h2.5M16.5 11H19M5 15h2.5M16.5 15H19" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" fill="none"/>"#);
sf_icon!(ICON_REFRESH, "sf-refresh", r#"<path d="M18.8 9A7.5 7.5 0 1 0 19.2 14.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M15.5 9h3.8V5.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_WRENCH, "sf-wrench", r#"<path d="M14.5 5.2a4.5 4.5 0 0 0-5.4 6.1l-4.8 4.8a1.6 1.6 0 1 0 2.3 2.3l4.8-4.8a4.5 4.5 0 0 0 6.1-5.4l-2.4 2.4-2.8-2.8z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
sf_icon!(ICON_EXTERNAL_LINK, "sf-external-link", r#"<path d="M14 4.5h5.5V10M10.5 13.5l9-9M18.5 13.5v5a1.5 1.5 0 0 1-1.5 1.5H5.5A1.5 1.5 0 0 1 4 18.5V7a1.5 1.5 0 0 1 1.5-1.5h5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_CHEVRON_UP, "sf-chevron-up", r#"<path d="M6.5 14.5L12 9l5.5 5.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_CHEVRON_DOWN, "sf-chevron-down", r#"<path d="M6.5 9.5L12 15l5.5-5.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_EYE, "sf-eye", r#"<path d="M2.5 12s3.8-5.8 9.5-5.8S21.5 12 21.5 12s-3.8 5.8-9.5 5.8S2.5 12 2.5 12z" fill="none" stroke="currentColor" stroke-width="1.8"/><circle cx="12" cy="12" r="2.6" fill="currentColor"/>"#);
sf_icon!(ICON_TRASH, "sf-trash", r#"<path d="M5 7h14M9.5 4h5M7.5 7l.8 12.2a1.5 1.5 0 0 0 1.5 1.3h4.4a1.5 1.5 0 0 0 1.5-1.3L16.5 7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
sf_icon!(ICON_SEARCH, "sf-search", r#"<circle cx="10.8" cy="10.8" r="6" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M15.4 15.4l4.4 4.4" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#);
sf_icon!(ICON_CHECKMARK, "sf-checkmark", r#"<path d="M5.5 12.5l4.2 4.2 8.8-9.2" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#);
sf_icon!(ICON_PIN, "sf-pin", r#"<path d="M9 4.5h6l-1 5 2.5 2.5v1.5H12.8V19l-.8 1.5-.8-1.5v-5.5H7.5V12L10 9.5z" fill="currentColor"/>"#);
sf_icon!(ICON_HOME, "sf-home", r#"<path d="M4 11.2L12 4.5l8 6.7V19a1.2 1.2 0 0 1-1.2 1.2H5.2A1.2 1.2 0 0 1 4 19z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#);
sf_icon!(ICON_GLOBE, "sf-globe", r#"<circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="1.7"/><ellipse cx="12" cy="12" rx="3.8" ry="8.5" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M3.8 12h16.4" stroke="currentColor" stroke-width="1.6"/>"#);
