use serde::{Deserialize, Serialize};

macro_rules! define_sf_symbols {
    ($($(#[$meta:meta])* $var:ident => $canon:literal $(| $alias:literal)*),* $(,)?) => {
        /// Strongly typed vector SF Symbol catalog rendered as GPU SVG paths (strictly zero Emoji/PUA).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
        pub enum SfSymbol { $($(#[$meta])* $var,)* }

        impl SfSymbol {
            /// Returns the canonical SF Symbol string identifier.
            pub const fn as_name(self) -> &'static str { match self { $(Self::$var => $canon,)* } }
            /// Parses canonical SF Symbol aliases used across `.rn` scripts and the prototype catalog.
            pub fn from_name(raw: &str) -> Option<Self> {
                let s = raw.trim();
                $(if s.eq_ignore_ascii_case($canon) $(|| s.eq_ignore_ascii_case($alias))* { return Some(Self::$var); })*
                None
            }
        }
    };
}

define_sf_symbols!(
    SunMax => "sun.max" | "sun" | "sun_max", CloudSun => "cloud.sun" | "cloud_sun",
    CloudRain => "cloud.rain" | "cloud_rain", CloudBolt => "cloud.bolt" | "cloud_bolt" | "thunderstorm",
    Cloud => "cloud", Snow => "snow" | "snowflake", Wind => "wind", Thermometer => "thermometer",
    Humidity => "humidity" | "drop", MapPin => "mappin" | "map.pin" | "location",
    Gear => "gearshape" | "gear" | "settings", Battery100 => "battery.100" | "battery" | "battery_100",
    BatteryBolt => "battery.bolt" | "battery_bolt", Laptop => "laptopcomputer" | "laptop" | "macbook",
    Iphone => "iphone" | "phone", Airpods => "airpods" | "headphones", Watch => "applewatch" | "watch",
    Mouse => "computermouse" | "mouse" | "magicmouse", Keyboard => "keyboard" | "magickeyboard",
    Trackpad => "trackpad" | "touchpad" | "magictrackpad", Gamepad => "gamecontroller" | "gamepad" | "controller",
    Calendar => "calendar", Clock => "clock", CheckCircle => "checkmark.circle.fill" | "check_circle",
    Circle => "circle", ListBullet => "list.bullet" | "list" | "list_bullet", Flame => "flame",
    Cpu => "cpu", Memorychip => "memorychip" | "ram", Network => "network" | "wifi",
    MusicNote => "music.note" | "music" | "music_note", Play => "play.fill" | "play",
    Pause => "pause.fill" | "pause", Forward => "forward.fill" | "forward" | "next",
    Backward => "backward.fill" | "backward" | "prev", SpeakerWave => "speaker.wave.2" | "speaker" | "volume",
    VolumeMute => "speaker.slash" | "mute" | "volume_mute", ChartLineUp => "chart.line.uptrend" | "chart_up",
    ChartLineDown => "chart.line.downtrend" | "chart_down", Photo => "photo" | "photos",
    Bolt => "bolt.fill" | "bolt" | "shortcuts", Clipboard => "doc.on.clipboard" | "clipboard",
    Folder => "folder", NoteText => "note.text" | "note" | "notes" | "note_text" | "doc.text",
    Terminal => "terminal", Lock => "lock", Moon => "moon.stars" | "moon", Timer => "timer" | "pomodoro",
    #[default] Sparkles => "sparkles", Layers => "square.stack.3d.up" | "layers" | "stack",
    Plus => "plus", Minus => "minus", Bars3 => "line.3.horizontal" | "bars3",
    Sliders => "slider.horizontal.3" | "sliders", ExclamationTriangle => "exclamationmark.triangle" | "warning",
    Bug => "ladybug" | "bug", Refresh => "arrow.clockwise" | "refresh",
    Wrench => "wrench.and.screwdriver" | "wrench", ExternalLink => "arrow.up.right.square" | "external_link",
    ChevronUp => "chevron.up", ChevronDown => "chevron.down", Eye => "eye", Trash => "trash",
    Search => "magnifyingglass" | "search", Checkmark => "checkmark", Pin => "pin", Home => "house" | "home",
    Globe => "globe",
);

/// Detects forbidden Unicode Emoji, Dingbats, Keycaps, Tags, Variation Selectors (`U+FE0F`), or
/// Private Use Area glyphs in widget strings so only vector [`SfSymbol`] icons appear.
pub fn contains_forbidden_emoji(text: &str) -> bool {
    if text.is_ascii() { return false; }
    text.chars().any(|ch| matches!(
        ch as u32,
        0x200D | 0x20E3 | 0x231A..=0x231B | 0x23E9..=0x23FA | 0x2600..=0x27BF | 0x2B50..=0x2B55
        | 0xE000..=0xF8FF | 0xFE00..=0xFE0F | 0x1F000..=0x1FAFF | 0xE0020..=0xE007F
        | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
    ))
}
