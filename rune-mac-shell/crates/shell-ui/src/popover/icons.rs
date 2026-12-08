use rune::Icon;

pub(super) static SPEAKER_ICON: Icon = Icon {
    name: "cc-speaker",
    view: 16.0,
    body: r#"<path d="M2.5 6.2h2.6l3.4-2.8v9.2L5.1 9.8H2.5a.8.8 0 0 1-.8-.8V7a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.8 5.4a3.6 3.6 0 0 1 0 5.2M12.7 3.6a6 6 0 0 1 0 8.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub(super) static SPEAKER_MUTED_ICON: Icon = Icon {
    name: "cc-speaker-muted",
    view: 16.0,
    body: r#"<path d="M2.5 6.2h2.6l3.4-2.8v9.2L5.1 9.8H2.5a.8.8 0 0 1-.8-.8V7a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.8 5.8l3.6 4.4M14.4 5.8l-3.6 4.4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

pub(super) static MUSIC_NOTE_ICON: Icon = Icon {
    name: "cc-music-note",
    view: 16.0,
    body: r#"<path d="M6.2 11.4V4.1l6.6-1.4v7.3" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/><circle cx="4.6" cy="11.6" r="1.9" fill="currentColor"/><circle cx="11.2" cy="10.2" r="1.9" fill="currentColor"/>"#,
};

pub(super) static MEDIA_PREV_ICON: Icon = Icon {
    name: "cc-media-prev",
    view: 16.0,
    body: r#"<rect x="2.6" y="4.2" width="1.6" height="7.6" rx="0.7" fill="currentColor"/><path d="M12.6 4.2L6.2 8l6.4 3.8V4.2z" fill="currentColor"/>"#,
};

pub(super) static MEDIA_PLAY_ICON: Icon = Icon {
    name: "cc-media-play",
    view: 16.0,
    body: r#"<path d="M4.8 3.6l7.8 4.4-7.8 4.4V3.6z" fill="currentColor"/>"#,
};

pub(super) static MEDIA_PAUSE_ICON: Icon = Icon {
    name: "cc-media-pause",
    view: 16.0,
    body: r#"<rect x="4.2" y="3.5" width="2.6" height="9" rx="0.9" fill="currentColor"/><rect x="9.2" y="3.5" width="2.6" height="9" rx="0.9" fill="currentColor"/>"#,
};

pub(super) static MEDIA_NEXT_ICON: Icon = Icon {
    name: "cc-media-next",
    view: 16.0,
    body: r#"<path d="M3.4 4.2L9.8 8l-6.4 3.8V4.2z" fill="currentColor"/><rect x="11.8" y="4.2" width="1.6" height="7.6" rx="0.7" fill="currentColor"/>"#,
};

pub(super) static DOCK_TOGGLE_ICON: Icon = Icon {
    name: "cc-dock-toggle",
    view: 16.0,
    body: r#"<rect x="2" y="3" width="12" height="10" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.35"/><rect x="4.2" y="9.8" width="7.6" height="1.6" rx="0.8" fill="currentColor"/>"#,
};

pub(super) static DESKTOP_TOGGLE_ICON: Icon = Icon {
    name: "cc-desktop-toggle",
    view: 16.0,
    body: r#"<rect x="2.4" y="2.6" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="9.2" y="2.6" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="2.4" y="9" width="4.4" height="4.4" rx="1.1" fill="currentColor"/><rect x="9.2" y="9" width="4.4" height="4.4" rx="1.1" fill="currentColor"/>"#,
};

pub(super) static BLUETOOTH_ICON: Icon = Icon {
    name: "cc-bluetooth",
    view: 24.0,
    body: r#"<path d="M7.2 7.4l9.6 9.2-4.8 4.1V3.3l4.8 4.1-9.6 9.2" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp `24×24` centered Ethernet RJ45 socket vector emblem (latch notch + 4 gold-pin contacts;
/// NEVER Wi-Fi arcs). Shared between Control Center Wired module and MenuBar dual-stack indicator.
pub static ETHERNET_RJ45_ICON: Icon = Icon {
    name: "cc-ethernet-rj45",
    view: 24.0,
    body: r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linejoin="round"/><path d="M8.5 4.5v2.7h7V4.5" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linejoin="round"/><path d="M8.3 14.3v4.9M10.75 14.3v4.9M13.25 14.3v4.9M15.7 14.3v4.9" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered 3-bar Wi-Fi signal vector icon.
pub static WIFI_BARS_3_ICON: Icon = Icon {
    name: "cc-wifi-bars-3",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered 2-bar Wi-Fi signal vector icon (outer arc subtly dimmed).
pub static WIFI_BARS_2_ICON: Icon = Icon {
    name: "cc-wifi-bars-2",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" opacity="0.28"/><path d="M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered 1-bar Wi-Fi signal vector icon (outer + middle arcs dimmed).
pub static WIFI_BARS_1_ICON: Icon = Icon {
    name: "cc-wifi-bars-1",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round" opacity="0.28"/><path d="M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/><circle cx="12" cy="19.1" r="1.55" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered Wi-Fi Off / No Adapter slashed vector icon.
pub static WIFI_OFF_SLASH_ICON: Icon = Icon {
    name: "cc-wifi-off-slash",
    view: 24.0,
    body: r#"<path d="M2.9 9.2a12.8 12.8 0 0 1 18.2 0M6.3 12.8a8.1 8.1 0 0 1 11.4 0M9.7 16.3a3.3 3.3 0 0 1 4.6 0" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" opacity="0.42"/><circle cx="12" cy="19.1" r="1.45" fill="currentColor" opacity="0.48"/><path d="M4.2 4.2L19.8 19.8" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered padlock icon for secured Wi-Fi networks.
pub(super) static WIFI_LOCK_ICON: Icon = Icon {
    name: "cc-wifi-lock",
    view: 24.0,
    body: r#"<rect x="5.5" y="10.8" width="13" height="9.2" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M8.5 10.8V8.1a3.5 3.5 0 0 1 7 0v2.7" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered copy emblem for `[ Copy IP ]`.
pub(super) static COPY_ICON: Icon = Icon {
    name: "cc-copy-ip",
    view: 24.0,
    body: r#"<rect x="8.8" y="8.8" width="10.7" height="10.7" rx="2.0" fill="none" stroke="currentColor" stroke-width="1.85"/><path d="M15.2 8.8V6.5a2.0 2.0 0 0 0-2.0-2.0H6.5a2.0 2.0 0 0 0-2.0 2.0v6.7a2.0 2.0 0 0 0 2.0 2.0h2.3" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered headphones emblem for Bluetooth audio devices.
pub(super) static BT_AUDIO_ICON: Icon = Icon {
    name: "cc-bt-audio",
    view: 24.0,
    body: r#"<path d="M4.5 13.5v-1.2a7.5 7.5 0 0 1 15 0v1.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><rect x="3.5" y="13.0" width="3.8" height="6.8" rx="1.8" fill="currentColor"/><rect x="16.7" y="13.0" width="3.8" height="6.8" rx="1.8" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered peripheral device emblem for non-audio Bluetooth devices.
pub(super) static BT_DEVICE_ICON: Icon = Icon {
    name: "cc-bt-device",
    view: 24.0,
    body: r#"<rect x="6.6" y="3.8" width="10.8" height="16.4" rx="5.4" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M12 7.5v3.2" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
};

/// Crisp `24×24` centered eye-open icon for password reveal toggle.
pub(super) static EYE_OPEN_ICON: Icon = Icon {
    name: "cc-eye-open",
    view: 24.0,
    body: r#"<path d="M2.5 12s3.5-5.8 9.5-5.8S21.5 12 21.5 12s-3.5 5.8-9.5 5.8S2.5 12 2.5 12z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.6" fill="currentColor"/>"#,
};

/// Crisp `24×24` centered eye-closed icon for password hide toggle.
pub(super) static EYE_CLOSED_ICON: Icon = Icon {
    name: "cc-eye-closed",
    view: 24.0,
    body: r#"<path d="M3.2 12s3.2-5.4 8.8-5.4c1.9 0 3.6.6 5 1.5M20.8 12s-3.2 5.4-8.8 5.4c-1.9 0-3.6-.6-5-1.5M4 4l16 16" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Resolves the crisp `24×24` Wi-Fi vector icon for `(adapter_present, radio_on, connected, bars)`.
#[inline]
pub fn wifi_signal_icon_for_bars(
    adapter_present: bool,
    radio_on: bool,
    connected: bool,
    signal_bars: Option<u8>,
) -> &'static Icon {
    if !adapter_present || !radio_on {
        return &WIFI_OFF_SLASH_ICON;
    }
    if !connected {
        return &WIFI_BARS_3_ICON;
    }
    match signal_bars.unwrap_or(3) {
        0 | 1 => &WIFI_BARS_1_ICON,
        2 => &WIFI_BARS_2_ICON,
        _ => &WIFI_BARS_3_ICON,
    }
}

pub(super) static PC_MONITOR_ICON: Icon = Icon {
    name: "about-pc-monitor",
    view: 24.0,
    body: r#"<rect x="2.5" y="3.5" width="19" height="13" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M8.5 20.5h7M12 16.5v4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};

pub(super) static REDUCE_MOTION_ICON: Icon = Icon {
    name: "cc-reduce-motion",
    view: 16.0,
    body: r#"<circle cx="9.8" cy="8" r="4.2" fill="none" stroke="currentColor" stroke-width="1.4"/><circle cx="6.2" cy="8" r="3.4" fill="none" stroke="currentColor" stroke-width="1.2" opacity="0.55"/>"#,
};

/// Mathematically centered 2-arc crescent (`moon.fill`) on a unified `24×24` canvas
/// (exact bounding box `[3.54, 20.46] × [3.54, 20.46]`, center `(12.00, 12.00)`).
pub(super) static DND_MOON_ICON: Icon = Icon {
    name: "cc-do-not-disturb",
    view: 24.0,
    body: r#"<path d="M10.89 3.54A8.5 8.5 0 1 0 20.46 13.11A6.9 6.9 0 0 1 10.89 3.54Z" fill="currentColor"/>"#,
};

pub(super) static SUN_ICON: Icon = Icon {
    name: "cc-display-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="3.1" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

/// Crisp 24×24 centered right chevron for expanding the Sound output device switcher.
pub(super) static CC_CHEVRON_RIGHT_ICON: Icon = Icon {
    name: "cc-chevron-right",
    view: 24.0,
    body: r#"<path d="M9.5 6.5L15 12l-5.5 5.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered down chevron shown when the Sound output device switcher is expanded.
pub(super) static CC_CHEVRON_DOWN_ICON: Icon = Icon {
    name: "cc-chevron-down",
    view: 24.0,
    body: r#"<path d="M6.5 9.5L12 15l5.5-5.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered checkmark for the active default audio output device.
pub(super) static CC_CHECKMARK_ICON: Icon = Icon {
    name: "cc-checkmark",
    view: 24.0,
    body: r#"<path d="M5.5 12.6l4.2 4.2L18.5 7.5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp 24×24 centered Night Shift (warm sun-moon) emblem.
pub(super) static CC_NIGHT_SHIFT_ICON: Icon = Icon {
    name: "cc-night-shift",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="4.4" fill="none" stroke="currentColor" stroke-width="1.9"/><path d="M12 3.2v2.2M12 18.6v2.2M3.2 12h2.2M18.6 12h2.2M5.8 5.8l1.6 1.6M16.6 16.6l1.6 1.6M18.2 5.8l-1.6 1.6M7.4 16.6l-1.6 1.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M12.2 7.8a4.2 4.2 0 1 0 0 8.4a3.2 3.2 0 0 1 0-8.4z" fill="currentColor"/>"#,
};

/// Crisp 24×24 centered Energy Saver / Low Power leaf-bolt emblem.
pub(super) static CC_ENERGY_SAVER_ICON: Icon = Icon {
    name: "cc-energy-saver",
    view: 24.0,
    body: r#"<path d="M13.2 3.2L6.6 13h5l-1.1 7.8L17.4 11h-5l.8-7.8z" fill="currentColor"/>"#,
};

/// Crisp 24×24 centered Notification bell emblem.
pub(super) static NC_BELL_ICON: Icon = Icon {
    name: "nc-bell",
    view: 24.0,
    body: r#"<path d="M18 15.2V10a6 6 0 1 0-12 0v5.2l-1.6 1.9a.7.7 0 0 0 .54 1.15h14.12a.7.7 0 0 0 .54-1.15L18 15.2z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/><path d="M9.8 18.6a2.3 2.3 0 0 0 4.4 0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};

/// Crisp 24×24 centered close/dismiss `×` glyph for individual notification cards.
pub(super) static NC_DISMISS_X_ICON: Icon = Icon {
    name: "nc-dismiss-x",
    view: 24.0,
    body: r#"<path d="M7.5 7.5l9 9M16.5 7.5l-9 9" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>"#,
};

pub(super) static STACK_FOLDER_ICON: Icon = Icon {
    name: "downloads-stack-folder",
    view: 16.0,
    body: r#"<path d="M2 4.4A1.4 1.4 0 0 1 3.4 3h2.8l1.4 1.5h5A1.4 1.4 0 0 1 14 5.9v5.7A1.4 1.4 0 0 1 12.6 13H3.4A1.4 1.4 0 0 1 2 11.6V4.4z" fill="currentColor" opacity="0.28"/><path d="M2 4.4A1.4 1.4 0 0 1 3.4 3h2.8l1.4 1.5h5A1.4 1.4 0 0 1 14 5.9v5.7A1.4 1.4 0 0 1 12.6 13H3.4A1.4 1.4 0 0 1 2 11.6V4.4z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

pub(super) static STACK_FILE_ICON: Icon = Icon {
    name: "downloads-stack-file",
    view: 16.0,
    body: r#"<path d="M4 2.4h5l3 3v8.2A1.2 1.2 0 0 1 10.8 14.8H4A1.2 1.2 0 0 1 2.8 13.6V3.6A1.2 1.2 0 0 1 4 2.4z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M9 2.4v3h3" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/>"#,
};

pub(super) static STACK_EXPLORER_ICON: Icon = Icon {
    name: "downloads-stack-explorer",
    view: 16.0,
    body: r#"<path d="M6.2 3.5H3.8A1.3 1.3 0 0 0 2.5 4.8v7.4a1.3 1.3 0 0 0 1.3 1.3h7.4a1.3 1.3 0 0 0 1.3-1.3V9.8" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><path d="M8.8 2.5h4.7v4.7M13.3 2.7L7.4 8.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// Crisp `24×24` lightning bolt emblem centered inside the Battery popover hero glyph.
pub(super) static BATTERY_HERO_BOLT_ICON: Icon = Icon {
    name: "battery-hero-bolt",
    view: 24.0,
    body: r#"<path d="M13.4 2.5L6.2 13h5.2l-1.3 8.5L17.8 11h-5.2l.8-8.5z" fill="currentColor"/>"#,
};

/// Dark knockout halo rendered beneath [`BATTERY_HERO_BOLT_ICON`] so the white bolt stays sharp
/// over green/amber/light battery fills.
pub(super) static BATTERY_HERO_BOLT_KNOCKOUT_ICON: Icon = Icon {
    name: "battery-hero-bolt-knockout",
    view: 24.0,
    body: r#"<path d="M13.4 2.5L6.2 13h5.2l-1.3 8.5L17.8 11h-5.2l.8-8.5z" fill="currentColor" stroke="currentColor" stroke-width="2.6" stroke-linejoin="round"/>"#,
};

/// Crisp `24×24` Stage Manager emblem (3 stacked side windows + active stage canvas).
pub(super) static CC_STAGE_MANAGER_ICON: Icon = Icon {
    name: "cc-stage-manager",
    view: 24.0,
    body: r#"<rect x="8.5" y="4.5" width="12.5" height="15" rx="2.4" fill="currentColor"/><rect x="3" y="5.5" width="3.5" height="3.2" rx="0.9" fill="currentColor" opacity="0.88"/><rect x="3" y="10.4" width="3.5" height="3.2" rx="0.9" fill="currentColor" opacity="0.72"/><rect x="3" y="15.3" width="3.5" height="3.2" rx="0.9" fill="currentColor" opacity="0.56"/>"#,
};
