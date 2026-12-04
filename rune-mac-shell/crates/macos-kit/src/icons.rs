//! Pure vector SF-Symbols-style `MacIcon` catalog (48 icons, including official Figma
//! filled checkmark, search clear/glass, chevrons, list disclosure & sort vectors) and all 21
//! official macOS 27 `PointerKind` vector cursors with verbatim native viewBoxes & exact hotspots.

use rune::Icon;

/// Pure vector SF-Symbols-style icon catalog for `macos-kit`.
pub struct MacIcon;

impl MacIcon {
    pub const APPLE: Icon = Icon {
        name: "mac-apple",
        view: 16.0,
        body: r#"<path d="M10.45 4.45c.58-.72.97-1.7.86-2.7-.84.04-1.88.57-2.48 1.28-.53.62-1.01 1.63-.88 2.6.94.07 1.91-.47 2.5-1.18z" fill="currentColor"/><path d="M12.66 8.48c-.02-1.66 1.36-2.46 1.42-2.5-.78-1.14-1.99-1.29-2.41-1.31-1.02-.11-2.01.61-2.53.61-.53 0-1.33-.6-2.19-.58-1.12.02-2.16.66-2.74 1.67-1.18 2.04-.3 5.06.84 6.71.56.81 1.22 1.72 2.09 1.69.84-.03 1.16-.54 2.18-.54 1.01 0 1.31.54 2.19.52.91-.02 1.48-.82 2.03-1.64.65-.94.91-1.86.93-1.91-.02-.01-1.79-.69-1.81-2.72z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 Checkbox checkmark (variable-width round-cap filled bezier,
    /// `vectors/track-2/glyphs_checkboxes.svg`).
    pub const CHECKMARK: Icon = Icon {
        name: "mac-checkmark",
        view: 16.0,
        body: r#"<path d="M6.874 13.135C7.299 13.135 7.621 12.974 7.839 12.64L13.123 4.546C13.284 4.293 13.353 4.074 13.353 3.855C13.353 3.28 12.917 2.865 12.319 2.865C11.917 2.865 11.676 3.015 11.423 3.395L6.84 10.659L4.496 7.724C4.267 7.447 4.025 7.321 3.681 7.321C3.083 7.321 2.647 7.747 2.647 8.334C2.647 8.587 2.727 8.817 2.945 9.071L5.909 12.686C6.162 12.997 6.461 13.135 6.863 13.135L6.874 13.135Z" fill="currentColor"/>"#,
    };

    pub const CHECKMARK_CIRCLE: Icon = Icon {
        name: "mac-checkmark-circle",
        view: 16.0,
        body: r#"<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.4 8.2l1.8 1.8 3.6-3.9" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const MINUS: Icon = Icon {
        name: "mac-minus",
        view: 16.0,
        body: r#"<path d="M3.2 8h9.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
    };

    pub const PLUS: Icon = Icon {
        name: "mac-plus",
        view: 16.0,
        body: r#"<path d="M8 3.2v9.6M3.2 8h9.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
    };

    pub const XMARK: Icon = Icon {
        name: "mac-xmark",
        view: 16.0,
        body: r#"<path d="M4.2 4.2l7.6 7.6M11.8 4.2l-7.6 7.6" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round"/>"#,
    };

    /// Official macOS 27 Search clear glyph (`U+100061`, filled circle with cut-out X,
    /// `vectors/track-4/search_clear_button.svg`).
    pub const XMARK_CIRCLE_FILL: Icon = Icon {
        name: "mac-xmark-circle-fill",
        view: 16.0,
        body: r#"<path d="M8 14.557C4.382 14.557 1.443 11.618 1.443 8C1.443 4.382 4.382 1.443 8 1.443C11.618 1.443 14.557 4.382 14.557 8C14.557 11.618 11.618 14.557 8 14.557ZM5.918 10.691C6.089 10.691 6.235 10.628 6.356 10.514L8 8.857L9.657 10.514C9.765 10.628 9.917 10.691 10.088 10.691C10.425 10.691 10.691 10.425 10.691 10.082C10.691 9.923 10.628 9.777 10.514 9.663L8.857 8.006L10.52 6.343C10.641 6.223 10.691 6.083 10.691 5.924C10.691 5.588 10.431 5.328 10.101 5.328C9.93 5.328 9.796 5.385 9.676 5.505L8 7.168L6.337 5.512C6.223 5.397 6.089 5.34 5.918 5.34C5.581 5.34 5.321 5.594 5.321 5.931C5.321 6.089 5.385 6.235 5.499 6.35L7.156 8.006L5.499 9.669C5.385 9.784 5.321 9.93 5.321 10.082C5.321 10.425 5.581 10.691 5.918 10.691Z" fill="currentColor" fill-rule="evenodd"/>"#,
    };

    /// Official macOS 27 SF Symbol `chevron.left` (`U+100189`, filled bezier outline).
    pub const CHEVRON_LEFT: Icon = Icon {
        name: "mac-chevron-left",
        view: 16.0,
        body: r#"<path d="M4.847 8C4.847 7.857 4.876 7.723 4.934 7.6C4.988 7.48 5.076 7.362 5.195 7.246L9.575 2.953C9.753 2.775 9.969 2.686 10.225 2.686C10.391 2.686 10.546 2.729 10.689 2.814C10.832 2.895 10.946 3.006 11.031 3.145C11.112 3.284 11.153 3.439 11.153 3.609C11.153 3.864 11.054 4.092 10.857 4.293L7.034 8.006L10.857 11.712C11.054 11.906 11.153 12.132 11.153 12.391C11.153 12.561 11.112 12.716 11.031 12.855C10.946 12.994 10.832 13.105 10.689 13.186C10.546 13.271 10.391 13.313 10.225 13.313C9.969 13.313 9.753 13.226 9.575 13.052L5.195 8.76C5.076 8.644 4.988 8.524 4.934 8.4C4.88 8.28 4.851 8.147 4.847 8Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 SF Symbol `chevron.right` (`U+10018A`, filled bezier outline,
    /// `vectors/track-5/list_disclosure_unselected.svg`).
    pub const CHEVRON_RIGHT: Icon = Icon {
        name: "mac-chevron-right",
        view: 16.0,
        body: r#"<path d="M11.153 8C11.153 8.143 11.124 8.277 11.066 8.4C11.012 8.52 10.924 8.638 10.805 8.754L6.425 13.047C6.247 13.225 6.031 13.314 5.775 13.314C5.609 13.314 5.454 13.271 5.311 13.186C5.168 13.105 5.054 12.994 4.969 12.855C4.888 12.716 4.847 12.561 4.847 12.391C4.847 12.136 4.946 11.908 5.143 11.707L8.966 7.994L5.143 4.288C4.946 4.094 4.847 3.868 4.847 3.609C4.847 3.439 4.888 3.284 4.969 3.145C5.054 3.006 5.168 2.895 5.311 2.814C5.454 2.729 5.609 2.687 5.775 2.687C6.031 2.687 6.247 2.774 6.425 2.948L10.805 7.24C10.924 7.356 11.012 7.476 11.066 7.6C11.12 7.72 11.149 7.853 11.153 8Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 SF Symbol `chevron.up` (`U+100187`, filled bezier outline).
    pub const CHEVRON_UP: Icon = Icon {
        name: "mac-chevron-up",
        view: 16.0,
        body: r#"<path d="M7.994 4.847C8.273 4.847 8.528 4.961 8.76 5.19L13.052 9.581C13.138 9.67 13.203 9.766 13.25 9.871C13.292 9.979 13.314 10.095 13.314 10.219C13.314 10.393 13.273 10.549 13.192 10.689C13.107 10.832 12.994 10.944 12.855 11.025C12.716 11.11 12.561 11.153 12.391 11.153C12.132 11.153 11.904 11.054 11.707 10.857L7.756 6.791L8.226 6.791L4.287 10.857C4.09 11.054 3.864 11.153 3.609 11.153C3.439 11.153 3.284 11.11 3.145 11.025C3.006 10.944 2.895 10.832 2.814 10.689C2.729 10.549 2.686 10.393 2.686 10.219C2.686 9.967 2.773 9.755 2.948 9.581L7.234 5.19C7.35 5.074 7.47 4.988 7.594 4.934C7.718 4.88 7.851 4.851 7.994 4.847Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 SF Symbol `chevron.down` (`U+100188`, filled bezier outline,
    /// `vectors/track-5/list_disclosure_unselected.svg`).
    pub const CHEVRON_DOWN: Icon = Icon {
        name: "mac-chevron-down",
        view: 16.0,
        body: r#"<path d="M8.006 11.153C7.727 11.153 7.472 11.039 7.24 10.81L2.948 6.419C2.862 6.33 2.797 6.234 2.75 6.129C2.708 6.021 2.686 5.905 2.686 5.781C2.686 5.607 2.727 5.451 2.808 5.311C2.893 5.168 3.006 5.056 3.145 4.975C3.284 4.89 3.439 4.847 3.609 4.847C3.868 4.847 4.096 4.946 4.293 5.143L8.244 9.209L7.774 9.209L11.713 5.143C11.91 4.946 12.136 4.847 12.391 4.847C12.561 4.847 12.716 4.89 12.855 4.975C12.994 5.056 13.105 5.168 13.186 5.311C13.271 5.451 13.314 5.607 13.314 5.781C13.314 6.033 13.227 6.245 13.052 6.419L8.766 10.81C8.65 10.926 8.53 11.012 8.406 11.066C8.282 11.12 8.149 11.149 8.006 11.153Z" fill="currentColor"/>"#,
    };

    pub const CHEVRON_UP_DOWN: Icon = Icon {
        name: "mac-chevron-up-down",
        view: 16.0,
        body: r#"<path d="M5 6.2L8 3.2l3 3M5 9.8L8 12.8l3-3" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    /// Official macOS 27 Search magnifying glass (`U+1002AB`, solid-outline path,
    /// `vectors/track-4/search_magnifying_glass.svg`).
    pub const SEARCH: Icon = Icon {
        name: "mac-search",
        view: 16.0,
        body: r#"<path d="M1.735 6.845C1.735 3.995 4.052 1.678 6.902 1.678C9.752 1.678 12.069 3.995 12.069 6.845C12.069 7.956 11.707 8.984 11.104 9.815L14.005 12.723C14.176 12.9 14.265 13.135 14.265 13.389C14.265 13.916 13.878 14.322 13.338 14.322C13.091 14.322 12.843 14.24 12.665 14.056L9.746 11.136C8.933 11.688 7.962 12.012 6.902 12.012C4.052 12.012 1.735 9.695 1.735 6.845ZM3.055 6.845C3.055 8.971 4.775 10.691 6.902 10.691C9.028 10.691 10.748 8.971 10.748 6.845C10.748 4.718 9.028 2.998 6.902 2.998C4.775 2.998 3.055 4.718 3.055 6.845Z" fill="currentColor" fill-rule="evenodd"/>"#,
    };

    pub const SLIDERS_HORIZONTAL: Icon = Icon {
        name: "mac-sliders-horizontal",
        view: 16.0,
        body: r#"<rect x="2.1" y="3.2" width="11.8" height="4.2" rx="2.1" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="5.2" cy="5.3" r="1.45" fill="currentColor"/><rect x="2.1" y="8.8" width="11.8" height="4.2" rx="2.1" fill="currentColor" opacity="0.22"/><rect x="2.1" y="8.8" width="11.8" height="4.2" rx="2.1" fill="none" stroke="currentColor" stroke-width="1.35"/><circle cx="10.8" cy="10.9" r="1.45" fill="currentColor"/>"#,
    };

    pub const GEAR: Icon = Icon {
        name: "mac-gear",
        view: 16.0,
        body: r#"<path d="M6.9 2.1h2.2l.4 1.6c.4.15.8.35 1.15.6l1.55-.55 1.1 1.9-1.2 1.05c.06.42.06.88 0 1.3l1.2 1.05-1.1 1.9-1.55-.55c-.35.25-.75.45-1.15.6l-.4 1.6H6.9l-.4-1.6a4.4 4.4 0 0 1-1.15-.6l-1.55.55-1.1-1.9 1.2-1.05a4.5 4.5 0 0 1 0-1.3L2.7 5.65l1.1-1.9 1.55.55c.35-.25.75-.45 1.15-.6l.4-1.6z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><circle cx="8" cy="7.35" r="1.95" fill="none" stroke="currentColor" stroke-width="1.35"/>"#,
    };

    pub const BELL: Icon = Icon {
        name: "mac-bell",
        view: 16.0,
        body: r#"<path d="M8 2.2v1M4.3 10.6V7a3.7 3.7 0 0 1 7.4 0v3.6c0 .6.4 1.1.95 1.35H3.35c.55-.25.95-.75.95-1.35z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.5 12.6a1.55 1.55 0 0 0 3 0" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
    };

    /// Mathematically centered 2-arc crescent (`moon.fill`) on a unified `24×24` canvas
    /// (exact bounding box `[3.54, 20.46] × [3.54, 20.46]`, center `(12.00, 12.00)`).
    pub const MOON: Icon = Icon {
        name: "mac-moon",
        view: 24.0,
        body: r#"<path d="M10.89 3.54A8.5 8.5 0 1 0 20.46 13.11A6.9 6.9 0 0 1 10.89 3.54Z" fill="currentColor"/>"#,
    };

    /// Mathematically centered 8-ray sun (`sun.max`) on a unified `24×24` canvas
    /// (exact stroked bounding box `[3.00, 21.00] × [3.00, 21.00]`, center `(12.00, 12.00)`).
    pub const SUN: Icon = Icon {
        name: "mac-sun",
        view: 24.0,
        body: r#"<circle cx="12" cy="12" r="3.8" fill="currentColor" opacity="0.22"/><circle cx="12" cy="12" r="3.8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M12 3.9v2.0M12 18.1v2.0M3.9 12h2.0M18.1 12h2.0M6.27 6.27l1.42 1.42M16.31 16.31l1.42 1.42M17.73 6.27l-1.42 1.42M7.69 16.31l-1.42 1.42" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
    };

    pub const WIFI: Icon = Icon {
        name: "mac-wifi",
        view: 16.0,
        body: r#"<path d="M1.9 6.0a8.6 8.6 0 0 1 12.2 0M4.3 8.5a5.2 5.2 0 0 1 7.4 0M6.6 10.9a2.0 2.0 0 0 1 2.8 0" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="8" cy="13.0" r="1.15" fill="currentColor"/>"#,
    };

    pub const BLUETOOTH: Icon = Icon {
        name: "mac-bluetooth",
        view: 16.0,
        body: r#"<path d="M4.8 5.1l6.4 5.8-3.2 2.7V2.4l3.2 2.7-6.4 5.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const LOCK: Icon = Icon {
        name: "mac-lock",
        view: 16.0,
        body: r#"<rect x="3.5" y="7.2" width="9" height="6.3" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.4 7.2V5.3a2.6 2.6 0 0 1 5.2 0v1.9" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
    };

    pub const UNLOCK: Icon = Icon {
        name: "mac-unlock",
        view: 16.0,
        body: r#"<rect x="3.5" y="7.2" width="9" height="6.3" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.4 7.2V5.3a2.6 2.6 0 0 1 5.1-.7" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
    };

    pub const EYE: Icon = Icon {
        name: "mac-eye",
        view: 16.0,
        body: r#"<path d="M1.6 8c1.4-2.5 3.7-3.9 6.4-3.9S13 5.5 14.4 8c-1.4 2.5-3.7 3.9-6.4 3.9S3 10.5 1.6 8z" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linejoin="round"/><circle cx="8" cy="8" r="1.95" fill="currentColor"/>"#,
    };

    pub const EYE_SLASH: Icon = Icon {
        name: "mac-eye-slash",
        view: 16.0,
        body: r#"<path d="M2.2 8c1.3-2.3 3.4-3.6 5.8-3.6 1.1 0 2.1.3 3 .8M13.8 8c-1.3 2.3-3.4 3.6-5.8 3.6-1.1 0-2.1-.3-3-.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/><path d="M2.5 13.5L13.5 2.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
    };

    pub const FOLDER: Icon = Icon {
        name: "mac-folder",
        view: 16.0,
        body: r#"<path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h2.7l1.3 1.5h5A1.5 1.5 0 0 1 14 6v5.5A1.5 1.5 0 0 1 12.5 13h-9A1.5 1.5 0 0 1 2 11.5v-7z" fill="currentColor" opacity="0.24"/><path d="M2 4.5A1.5 1.5 0 0 1 3.5 3h2.7l1.3 1.5h5A1.5 1.5 0 0 1 14 6v5.5A1.5 1.5 0 0 1 12.5 13h-9A1.5 1.5 0 0 1 2 11.5v-7z" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linejoin="round"/>"#,
    };

    pub const DOC: Icon = Icon {
        name: "mac-doc",
        view: 16.0,
        body: r#"<path d="M4.2 2.2h4.7l3.3 3.3v8.1a1.2 1.2 0 0 1-1.2 1.2H4.2A1.2 1.2 0 0 1 3 13.6V3.4a1.2 1.2 0 0 1 1.2-1.2z" fill="currentColor" opacity="0.16"/><path d="M4.2 2.2h4.7l3.3 3.3v8.1a1.2 1.2 0 0 1-1.2 1.2H4.2A1.2 1.2 0 0 1 3 13.6V3.4a1.2 1.2 0 0 1 1.2-1.2z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8.9 2.2v3.3h3.3M5.4 8.2h4.6M5.4 10.8h3.4" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const TRASH: Icon = Icon {
        name: "mac-trash",
        view: 16.0,
        body: r#"<path d="M3.2 4.4h9.6M6 4.4V3.1a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.3M4.4 4.4l.6 8.3a1 1 0 0 0 1 .9h4a1 1 0 0 0 1-.9l.6-8.3" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const SHARE: Icon = Icon {
        name: "mac-share",
        view: 16.0,
        body: r#"<path d="M8 2.4v7.4M5.3 5L8 2.3 10.7 5M3.5 8.6v4a1.2 1.2 0 0 0 1.2 1.2h6.6a1.2 1.2 0 0 0 1.2-1.2v-4" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const REFRESH: Icon = Icon {
        name: "mac-refresh",
        view: 16.0,
        body: r#"<path d="M12.8 6.4A5 5 0 1 0 13 9.2" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/><path d="M10.4 6.5h2.7V3.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const INFO_CIRCLE: Icon = Icon {
        name: "mac-info-circle",
        view: 16.0,
        body: r#"<circle cx="8" cy="8" r="5.8" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M8 7.4v3.8" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="8" cy="5.1" r="0.9" fill="currentColor"/>"#,
    };

    pub const EXCLAMATION_TRIANGLE: Icon = Icon {
        name: "mac-exclamation-triangle",
        view: 16.0,
        body: r#"<path d="M6.9 2.7L1.9 11.7a1.25 1.25 0 0 0 1.1 1.85h10a1.25 1.25 0 0 0 1.1-1.85L9.1 2.7a1.25 1.25 0 0 0-2.2 0z" fill="currentColor" opacity="0.16"/><path d="M6.9 2.7L1.9 11.7a1.25 1.25 0 0 0 1.1 1.85h10a1.25 1.25 0 0 0 1.1-1.85L9.1 2.7a1.25 1.25 0 0 0-2.2 0z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/><path d="M8 5.9v3.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="8" cy="11.2" r="0.95" fill="currentColor"/>"#,
    };

    pub const STAR: Icon = Icon {
        name: "mac-star",
        view: 16.0,
        body: r#"<path d="M8 2.1l1.85 3.75 4.15.6-3 2.92.71 4.13L8 11.55l-3.71 1.95.71-4.13-3-2.92 4.15-.6L8 2.1z" fill="currentColor" opacity="0.22"/><path d="M8 2.1l1.85 3.75 4.15.6-3 2.92.71 4.13L8 11.55l-3.71 1.95.71-4.13-3-2.92 4.15-.6L8 2.1z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
    };

    pub const HEART: Icon = Icon {
        name: "mac-heart",
        view: 16.0,
        body: r#"<path d="M8 13.5s-5.3-3.35-5.3-7A3.05 3.05 0 0 1 8 4.65a3.05 3.05 0 0 1 5.3 1.85c0 3.65-5.3 7-5.3 7z" fill="currentColor" opacity="0.22"/><path d="M8 13.5s-5.3-3.35-5.3-7A3.05 3.05 0 0 1 8 4.65a3.05 3.05 0 0 1 5.3 1.85c0 3.65-5.3 7-5.3 7z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
    };

    pub const PLAY: Icon = Icon {
        name: "mac-play",
        view: 16.0,
        body: r#"<path d="M4.8 3.4l8 4.6-8 4.6V3.4z" fill="currentColor"/>"#,
    };

    pub const PAUSE: Icon = Icon {
        name: "mac-pause",
        view: 16.0,
        body: r#"<rect x="4.2" y="3.4" width="2.6" height="9.2" rx="0.9" fill="currentColor"/><rect x="9.2" y="3.4" width="2.6" height="9.2" rx="0.9" fill="currentColor"/>"#,
    };

    pub const SPEAKER_WAVE: Icon = Icon {
        name: "mac-speaker-wave",
        view: 16.0,
        body: r#"<path d="M2.4 6.1h2.5l3.5-2.9v9.6L4.9 9.9H2.4a.8.8 0 0 1-.8-.8V6.9a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.8 5.4a3.7 3.7 0 0 1 0 5.2M12.9 3.6a6.2 6.2 0 0 1 0 8.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
    };

    pub const SPEAKER_SLASH: Icon = Icon {
        name: "mac-speaker-slash",
        view: 16.0,
        body: r#"<path d="M2.4 6.1h2.5l3.5-2.9v9.6L4.9 9.9H2.4a.8.8 0 0 1-.8-.8V6.9a.8.8 0 0 1 .8-.8z" fill="currentColor"/><path d="M10.7 5.7l3.6 4.6M14.3 5.7l-3.6 4.6" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
    };

    pub const SIDEBAR_LEFT: Icon = Icon {
        name: "mac-sidebar-left",
        view: 16.0,
        body: r#"<rect x="2" y="2.8" width="12" height="10.4" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M6.2 2.8v10.4M3.6 5.5h1.2M3.6 7.8h1.2M3.6 10.1h1.2" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
    };

    pub const SPARKLES: Icon = Icon {
        name: "mac-sparkles",
        view: 16.0,
        body: r#"<path d="M7.0 2.0l1.15 3.35L11.5 6.5 8.15 7.65 7.0 11.0 5.85 7.65 2.5 6.5l3.35-1.15L7.0 2.0z" fill="currentColor"/><path d="M12.1 9.1l.65 1.75 1.75.65-1.75.65-.65 1.75-.65-1.75-1.75-.65 1.75-.65.65-1.75z" fill="currentColor"/>"#,
    };

    pub const COMMAND: Icon = Icon {
        name: "mac-command",
        view: 16.0,
        body: r#"<path d="M5.7 5.7V4a1.7 1.7 0 1 0-1.7 1.7h1.7zm4.6 0V4A1.7 1.7 0 1 1 12 5.7h-1.7zM5.7 10.3V12A1.7 1.7 0 1 1 4 10.3h1.7zm4.6 0V12A1.7 1.7 0 1 0 12 10.3h-1.7zM5.7 5.7h4.6v4.6H5.7V5.7z" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linejoin="round"/>"#,
    };

    pub const OPTION: Icon = Icon {
        name: "mac-option",
        view: 16.0,
        body: r#"<path d="M2.2 4.4h3.3l4.6 7.2h3.7M9.6 4.4h4.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const SHIFT: Icon = Icon {
        name: "mac-shift",
        view: 16.0,
        body: r#"<path d="M8 2.4L2.6 8.3h3.1v5.1h4.6V8.3h3.1L8 2.4z" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linejoin="round"/>"#,
    };

    pub const CONTROL: Icon = Icon {
        name: "mac-control",
        view: 16.0,
        body: r#"<path d="M3.4 9.9L8 4.7l4.6 5.2" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    pub const DELETE_LEFT: Icon = Icon {
        name: "mac-delete-left",
        view: 16.0,
        body: r#"<path d="M5.5 3.6h7.2a1.3 1.3 0 0 1 1.3 1.3v6.2a1.3 1.3 0 0 1-1.3 1.3H5.5L2.0 8l3.5-4.4z" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linejoin="round"/><path d="M7.6 6.2l3.4 3.6M11.0 6.2L7.6 9.8" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
    };

    pub const RETURN_KEY: Icon = Icon {
        name: "mac-return",
        view: 16.0,
        body: r#"<path d="M12.6 4v4.4a1.2 1.2 0 0 1-1.2 1.2H3.6M6 6.8L3.3 9.6 6 12.4" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
    };

    /// Official macOS 27 List/Outline collapsed disclosure triangle (`U+10018A`,
    /// `vectors/track-5/list_disclosure_unselected.svg`).
    pub const LIST_DISCLOSURE_RIGHT: Icon = Icon {
        name: "mac-list-disclosure-right",
        view: 16.0,
        body: r#"<path d="M10.866 8C10.866 8.13 10.84 8.251 10.787 8.364C10.738 8.473 10.659 8.58 10.55 8.686L6.568 12.588C6.407 12.75 6.21 12.83 5.978 12.83C5.826 12.83 5.686 12.792 5.556 12.715C5.426 12.641 5.322 12.54 5.245 12.414C5.171 12.287 5.134 12.147 5.134 11.992C5.134 11.76 5.223 11.553 5.403 11.37L8.878 7.995L5.403 4.625C5.223 4.449 5.134 4.244 5.134 4.008C5.134 3.853 5.171 3.713 5.245 3.586C5.322 3.46 5.426 3.359 5.556 3.286C5.686 3.208 5.826 3.17 5.978 3.17C6.21 3.17 6.407 3.249 6.568 3.407L10.55 7.309C10.659 7.415 10.738 7.524 10.787 7.636C10.836 7.745 10.863 7.866 10.866 8Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 List/Outline expanded disclosure triangle (`U+100188`,
    /// `vectors/track-5/list_disclosure_unselected.svg`).
    pub const LIST_DISCLOSURE_DOWN: Icon = Icon {
        name: "mac-list-disclosure-down",
        view: 16.0,
        body: r#"<path d="M8.005 10.866C7.752 10.866 7.52 10.762 7.309 10.555L3.407 6.563C3.329 6.482 3.27 6.394 3.227 6.299C3.189 6.201 3.17 6.095 3.17 5.983C3.17 5.825 3.206 5.682 3.28 5.556C3.358 5.426 3.46 5.324 3.586 5.25C3.713 5.173 3.853 5.134 4.008 5.134C4.244 5.134 4.451 5.224 4.63 5.403L8.222 9.099L7.794 9.099L11.375 5.403C11.554 5.224 11.76 5.134 11.992 5.134C12.147 5.134 12.287 5.173 12.414 5.25C12.54 5.324 12.641 5.426 12.714 5.556C12.792 5.682 12.83 5.825 12.83 5.983C12.83 6.211 12.751 6.405 12.593 6.563L8.696 10.555C8.591 10.66 8.482 10.738 8.369 10.787C8.257 10.836 8.135 10.863 8.005 10.866Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 Table header sort ascending indicator (`U+100187`,
    /// `vectors/track-5/list_sort_indicator.svg`).
    pub const LIST_SORT_ASC: Icon = Icon {
        name: "mac-list-sort-asc",
        view: 16.0,
        body: r#"<path d="M2.945 9.842L7.46 5.221C7.614 5.058 7.794 4.977 8 4.977C8.103 4.981 8.2 5.005 8.291 5.049C8.382 5.088 8.465 5.145 8.54 5.221L13.055 9.842C13.189 9.973 13.256 10.135 13.256 10.329C13.256 10.459 13.225 10.576 13.161 10.679C13.102 10.781 13.021 10.865 12.918 10.928C12.815 10.991 12.699 11.023 12.568 11.023C12.37 11.023 12.204 10.952 12.07 10.809L7.715 6.348L8.291 6.348L3.93 10.809C3.8 10.952 3.634 11.023 3.432 11.023C3.301 11.023 3.185 10.991 3.082 10.928C2.979 10.865 2.896 10.781 2.833 10.679C2.773 10.576 2.744 10.459 2.744 10.329C2.744 10.234 2.76 10.145 2.791 10.062C2.827 9.979 2.878 9.905 2.945 9.842Z" fill="currentColor"/>"#,
    };

    /// Official macOS 27 Table header sort descending indicator (`U+100188`,
    /// `vectors/track-5/list_sort_indicator.svg`).
    pub const LIST_SORT_DESC: Icon = Icon {
        name: "mac-list-sort-desc",
        view: 16.0,
        body: r#"<path d="M8 11.02C7.802 11.02 7.622 10.941 7.46 10.782L2.945 6.161C2.878 6.098 2.827 6.026 2.791 5.947C2.76 5.864 2.744 5.775 2.744 5.68C2.744 5.55 2.773 5.431 2.833 5.324C2.896 5.218 2.979 5.135 3.082 5.075C3.185 5.012 3.301 4.98 3.432 4.98C3.622 4.98 3.788 5.052 3.93 5.194L8.291 9.661L7.715 9.661L12.07 5.194C12.212 5.052 12.378 4.98 12.568 4.98C12.699 4.98 12.815 5.012 12.918 5.075C13.021 5.135 13.102 5.218 13.161 5.324C13.225 5.431 13.256 5.55 13.256 5.68C13.256 5.866 13.189 6.026 13.055 6.161L8.54 10.782C8.465 10.862 8.382 10.921 8.291 10.96C8.2 11 8.103 11.02 8 11.02Z" fill="currentColor"/>"#,
    };

    /// Pure vector rounded capsule push-button icon (SF `capsule.inset.filled` style) for Buttons nav.
    pub const BUTTON_CAPSULE: Icon = Icon {
        name: "mac-button-capsule",
        view: 16.0,
        body: r#"<rect x="1.8" y="4.2" width="12.4" height="7.6" rx="3.8" fill="currentColor" opacity="0.22"/><rect x="1.8" y="4.2" width="12.4" height="7.6" rx="3.8" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.4 8h5.2" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
    };

    /// Pure vector rounded text-field + I-beam cursor icon (SF `character.textbox` style) for Inputs nav.
    pub const TEXT_CURSOR_FIELD: Icon = Icon {
        name: "mac-text-cursor-field",
        view: 16.0,
        body: r#"<rect x="1.8" y="3.8" width="12.4" height="8.4" rx="2.4" fill="currentColor" opacity="0.14"/><rect x="1.8" y="3.8" width="12.4" height="8.4" rx="2.4" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M5.4 5.7v4.6M4.3 5.7h2.2M4.3 10.3h2.2M8.4 8h3.4" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
    };

    /// Pure vector optical prism / ray icon for the Optical & Physics Lab nav entry.
    pub const OPTICAL_LENS: Icon = Icon {
        name: "mac-optical-lens",
        view: 16.0,
        body: r#"<circle cx="8" cy="8" r="5.6" fill="currentColor" opacity="0.14"/><circle cx="8" cy="8" r="5.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M5.2 6.0a3.5 3.5 0 0 1 4.8-1.0M10.8 10.0a3.5 3.5 0 0 1-4.8 1.0" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
    };

    /// Complete catalog of all `MacIcon` SF-Symbols-style pure vector icons.
    pub const ALL: &'static [(&'static str, &'static Icon)] = &[
        ("Apple", &Self::APPLE),
        ("Checkmark", &Self::CHECKMARK),
        ("Checkmark Circle", &Self::CHECKMARK_CIRCLE),
        ("Minus", &Self::MINUS),
        ("Plus", &Self::PLUS),
        ("Xmark", &Self::XMARK),
        ("Xmark Circle", &Self::XMARK_CIRCLE_FILL),
        ("Chevron Left", &Self::CHEVRON_LEFT),
        ("Chevron Right", &Self::CHEVRON_RIGHT),
        ("Chevron Up", &Self::CHEVRON_UP),
        ("Chevron Down", &Self::CHEVRON_DOWN),
        ("Chevron Up Down", &Self::CHEVRON_UP_DOWN),
        ("Search", &Self::SEARCH),
        ("Sliders", &Self::SLIDERS_HORIZONTAL),
        ("Gear", &Self::GEAR),
        ("Bell", &Self::BELL),
        ("Moon", &Self::MOON),
        ("Sun", &Self::SUN),
        ("Wi-Fi", &Self::WIFI),
        ("Bluetooth", &Self::BLUETOOTH),
        ("Lock", &Self::LOCK),
        ("Unlock", &Self::UNLOCK),
        ("Eye", &Self::EYE),
        ("Eye Slash", &Self::EYE_SLASH),
        ("Folder", &Self::FOLDER),
        ("Document", &Self::DOC),
        ("Trash", &Self::TRASH),
        ("Share", &Self::SHARE),
        ("Refresh", &Self::REFRESH),
        ("Info Circle", &Self::INFO_CIRCLE),
        ("Warning", &Self::EXCLAMATION_TRIANGLE),
        ("Star", &Self::STAR),
        ("Heart", &Self::HEART),
        ("Play", &Self::PLAY),
        ("Pause", &Self::PAUSE),
        ("Speaker Wave", &Self::SPEAKER_WAVE),
        ("Speaker Slash", &Self::SPEAKER_SLASH),
        ("Sidebar Left", &Self::SIDEBAR_LEFT),
        ("Sparkles", &Self::SPARKLES),
        ("Command", &Self::COMMAND),
        ("Option", &Self::OPTION),
        ("Shift", &Self::SHIFT),
        ("Control", &Self::CONTROL),
        ("Delete Left", &Self::DELETE_LEFT),
        ("Return", &Self::RETURN_KEY),
        ("List Disclosure Right", &Self::LIST_DISCLOSURE_RIGHT),
        ("List Disclosure Down", &Self::LIST_DISCLOSURE_DOWN),
        ("List Sort Asc", &Self::LIST_SORT_ASC),
        ("List Sort Desc", &Self::LIST_SORT_DESC),
        ("Button Capsule", &Self::BUTTON_CAPSULE),
        ("Text Cursor Field", &Self::TEXT_CURSOR_FIELD),
        ("Optical Lens", &Self::OPTICAL_LENS),
    ];
}

// ---------------------------------------------------------------------------
// All 21 Official macOS 27 `Pointers` Reference Vector Cursors
// ---------------------------------------------------------------------------

/// All 21 official macOS 27 `Pointers` cursor variants (`2302:7096`).
///
/// Every variant preserves verbatim official Figma coordinates with zero outer `translate(...)`
/// or `scale(...)` distortion, exposing exact [`Self::native_size`], [`Self::hotspot`], and
/// standalone [`Self::svg`] documents alongside Rune [`Self::icon`] descriptors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PointerKind {
    #[default]
    Default,
    DefaultWithMenuBadge,
    HandPointing,
    HandOpen,
    HandGrabbing,
    TextCursor,
    Cross,
    Move,
    ResizeLeft,
    ResizeRight,
    ResizeUp,
    ResizeDown,
    ResizeLeftRight,
    ResizeUpDown,
    ResizeNorthSouth,
    ResizeWestEast,
    ResizeNorthEastSouthWest,
    ResizeNorthWestSouthEast,
    ZoomIn,
    ZoomOut,
    Beachball,
}

static PTR_DEFAULT: Icon = Icon {
    name: "ptr-default",
    view: 29.0,
    body: r##"<path d="M14.501 11.8601L22.884 20.2611C23.937 21.3171 23.19 23.1191 21.699 23.1191L20.475 23.119L21.6908 26.0067C21.9038 26.5127 21.9068 27.0727 21.6998 27.5817C21.4918 28.0917 21.0978 28.4897 20.5898 28.7027C20.3338 28.8097 20.0658 28.8637 19.7918 28.8637C18.9608 28.8637 18.2158 28.3687 17.8938 27.6027L16.616 24.565L15.784 25.3031C14.703 26.2591 13 25.4921 13 24.0481V12.4811C13 11.6971 13.947 11.3051 14.501 11.8601Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M13.9995 13.1292C13.9995 12.9982 14.1585 12.9322 14.2505 13.0252L22.1585 20.9502C22.5895 21.3822 22.2835 22.1192 21.6735 22.1192L18.9695 22.1177L20.7691 26.3936C20.9961 26.9336 20.7421 27.5546 20.2031 27.7806C19.6621 28.0076 19.0421 27.7546 18.8161 27.2156L16.9985 22.8917L15.1385 24.5392C14.7225 24.9072 14.0806 24.6507 14.0066 24.1274L13.9995 24.0262V13.1292Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_DEFAULT_SVG: &str = r##"<svg width="28" height="29" viewBox="0 0 28 29" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14.501 11.8601L22.884 20.2611C23.937 21.3171 23.19 23.1191 21.699 23.1191L20.475 23.119L21.6908 26.0067C21.9038 26.5127 21.9068 27.0727 21.6998 27.5817C21.4918 28.0917 21.0978 28.4897 20.5898 28.7027C20.3338 28.8097 20.0658 28.8637 19.7918 28.8637C18.9608 28.8637 18.2158 28.3687 17.8938 27.6027L16.616 24.565L15.784 25.3031C14.703 26.2591 13 25.4921 13 24.0481V12.4811C13 11.6971 13.947 11.3051 14.501 11.8601Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M13.9995 13.1292C13.9995 12.9982 14.1585 12.9322 14.2505 13.0252L22.1585 20.9502C22.5895 21.3822 22.2835 22.1192 21.6735 22.1192L18.9695 22.1177L20.7691 26.3936C20.9961 26.9336 20.7421 27.5546 20.2031 27.7806C19.6621 28.0076 19.0421 27.7546 18.8161 27.2156L16.9985 22.8917L15.1385 24.5392C14.7225 24.9072 14.0806 24.6507 14.0066 24.1274L13.9995 24.0262V13.1292Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_DEFAULT_MENU: Icon = Icon {
    name: "ptr-default-menu-badge",
    view: 41.0,
    body: r##"<path d="M14.501 11.8601L22.884 20.2611C23.937 21.3171 23.19 23.1191 21.699 23.1191L18.252 23.1181L15.784 25.3031C14.703 26.2591 13 25.4921 13 24.0481V12.4811C13 11.6971 13.947 11.3051 14.501 11.8601Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M13.9995 13.1292V24.0262C13.9995 24.6162 14.6965 24.9302 15.1385 24.5392L17.8735 22.1182L21.6735 22.1192C22.2835 22.1192 22.5895 21.3822 22.1585 20.9502L14.2505 13.0252C14.1585 12.9322 13.9995 12.9982 13.9995 13.1292Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M27.8888 40.1186H20.1098C18.9448 40.1186 17.9998 39.1736 17.9998 38.0076V27.2296C17.9998 26.0636 18.9448 25.1186 20.1098 25.1186H27.8888C29.0548 25.1186 29.9998 26.0636 29.9998 27.2296V38.0076C29.9998 39.1736 29.0548 40.1186 27.8888 40.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M27.7495 39.1186H20.2495C19.5595 39.1186 18.9995 38.5586 18.9995 37.8686V27.3686C18.9995 26.6786 19.5595 26.1186 20.2495 26.1186H27.7495C28.4395 26.1186 28.9995 26.6786 28.9995 27.3686V37.8686C28.9995 38.5586 28.4395 39.1186 27.7495 39.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M26.4995 29.1186H21.4995C21.2235 29.1186 20.9995 28.8946 20.9995 28.6186C20.9995 28.3426 21.2235 28.1186 21.4995 28.1186H26.4995C26.7755 28.1186 26.9995 28.3426 26.9995 28.6186C26.9995 28.8946 26.7755 29.1186 26.4995 29.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M26.4995 37.1186H21.4995C21.2235 37.1186 20.9995 36.8946 20.9995 36.6186C20.9995 36.3426 21.2235 36.1186 21.4995 36.1186H26.4995C26.7755 36.1186 26.9995 36.3426 26.9995 36.6186C26.9995 36.8946 26.7755 37.1186 26.4995 37.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M27.0608 34.1186H20.9378C20.4198 34.1186 19.9998 33.6986 19.9998 33.1796V32.0576C19.9998 31.5386 20.4198 31.1186 20.9378 31.1186H27.0608C27.5788 31.1186 27.9998 31.5386 27.9998 32.0576V33.1796C27.9998 33.6986 27.5788 34.1186 27.0608 34.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M24.4995 33.1186H21.4995C21.2235 33.1186 20.9995 32.8946 20.9995 32.6186C20.9995 32.3426 21.2235 32.1186 21.4995 32.1186H24.4995C24.7755 32.1186 24.9995 32.3426 24.9995 32.6186C24.9995 32.8946 24.7755 33.1186 24.4995 33.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_DEFAULT_MENU_SVG: &str = r##"<svg width="30" height="41" viewBox="0 0 30 41" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14.501 11.8601L22.884 20.2611C23.937 21.3171 23.19 23.1191 21.699 23.1191L18.252 23.1181L15.784 25.3031C14.703 26.2591 13 25.4921 13 24.0481V12.4811C13 11.6971 13.947 11.3051 14.501 11.8601Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M13.9995 13.1292V24.0262C13.9995 24.6162 14.6965 24.9302 15.1385 24.5392L17.8735 22.1182L21.6735 22.1192C22.2835 22.1192 22.5895 21.3822 22.1585 20.9502L14.2505 13.0252C14.1585 12.9322 13.9995 12.9982 13.9995 13.1292Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M27.8888 40.1186H20.1098C18.9448 40.1186 17.9998 39.1736 17.9998 38.0076V27.2296C17.9998 26.0636 18.9448 25.1186 20.1098 25.1186H27.8888C29.0548 25.1186 29.9998 26.0636 29.9998 27.2296V38.0076C29.9998 39.1736 29.0548 40.1186 27.8888 40.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M27.7495 39.1186H20.2495C19.5595 39.1186 18.9995 38.5586 18.9995 37.8686V27.3686C18.9995 26.6786 19.5595 26.1186 20.2495 26.1186H27.7495C28.4395 26.1186 28.9995 26.6786 28.9995 27.3686V37.8686C28.9995 38.5586 28.4395 39.1186 27.7495 39.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M26.4995 29.1186H21.4995C21.2235 29.1186 20.9995 28.8946 20.9995 28.6186C20.9995 28.3426 21.2235 28.1186 21.4995 28.1186H26.4995C26.7755 28.1186 26.9995 28.3426 26.9995 28.6186C26.9995 28.8946 26.7755 29.1186 26.4995 29.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M26.4995 37.1186H21.4995C21.2235 37.1186 20.9995 36.8946 20.9995 36.6186C20.9995 36.3426 21.2235 36.1186 21.4995 36.1186H26.4995C26.7755 36.1186 26.9995 36.3426 26.9995 36.6186C26.9995 36.8946 26.7755 37.1186 26.4995 37.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M27.0608 34.1186H20.9378C20.4198 34.1186 19.9998 33.6986 19.9998 33.1796V32.0576C19.9998 31.5386 20.4198 31.1186 20.9378 31.1186H27.0608C27.5788 31.1186 27.9998 31.5386 27.9998 32.0576V33.1796C27.9998 33.6986 27.5788 34.1186 27.0608 34.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M24.4995 33.1186H21.4995C21.2235 33.1186 20.9995 32.8946 20.9995 32.6186C20.9995 32.3426 21.2235 32.1186 21.4995 32.1186H24.4995C24.7755 32.1186 24.9995 32.3426 24.9995 32.6186C24.9995 32.8946 24.7755 33.1186 24.4995 33.1186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_HAND_POINTING: Icon = Icon {
    name: "ptr-hand-pointing",
    view: 31.0,
    body: r##"<path d="M17.301 29.942C18.359 29.942 19.279 29.722 20.059 29.281C20.841 28.84 21.445 28.195 21.87 27.343C22.296 26.491 22.509 25.449 22.509 24.214V22.564C22.509 21.797 22.389 21.208 22.149 20.794C21.909 20.381 21.563 20.174 21.114 20.174V21.268C21.114 21.42 21.063 21.542 20.963 21.633C20.862 21.724 20.749 21.769 20.621 21.769C20.487 21.769 20.37 21.724 20.27 21.633C20.169 21.542 20.119 21.42 20.119 21.268V19.909C20.119 19.636 20.049 19.424 19.91 19.275C19.769 19.126 19.572 19.052 19.316 19.052C19.116 19.052 18.918 19.095 18.724 19.18V20.913C18.724 21.071 18.673 21.195 18.573 21.287C18.472 21.378 18.359 21.423 18.231 21.423C18.097 21.423 17.98 21.378 17.88 21.287C17.779 21.195 17.729 21.071 17.729 20.913V18.906C17.729 18.639 17.658 18.427 17.515 18.272C17.372 18.117 17.179 18.039 16.936 18.039C16.729 18.039 16.528 18.085 16.334 18.176V20.566C16.334 20.706 16.287 20.825 16.192 20.922C16.098 21.019 15.978 21.068 15.832 21.068C15.692 21.068 15.575 21.019 15.481 20.922C15.387 20.825 15.339 20.706 15.339 20.566V13.981C15.339 13.756 15.277 13.575 15.152 13.438C15.028 13.301 14.859 13.233 14.646 13.233C14.433 13.233 14.262 13.301 14.131 13.438C14 13.575 13.935 13.756 13.935 13.981V23.257C13.935 23.452 13.877 23.611 13.762 23.736C13.646 23.86 13.5 23.922 13.324 23.922C13.165 23.922 13.024 23.883 12.9 23.804C12.775 23.725 12.67 23.579 12.585 23.366L11.363 20.575C11.211 20.21 10.982 20.028 10.679 20.028C10.484 20.028 10.326 20.09 10.204 20.215C10.082 20.339 10.022 20.49 10.022 20.666C10.022 20.812 10.049 20.958 10.104 21.104L11.737 25.701C12.271 27.191 13.014 28.269 13.962 28.939C14.911 29.608 16.024 29.942 17.301 29.942ZM17.265 31C15.707 31 14.383 30.583 13.292 29.751C12.2 28.918 11.366 27.68 10.788 26.038L9.155 21.432C9.106 21.287 9.069 21.135 9.041 20.976C9.014 20.818 9 20.675 9 20.548C9 20.073 9.158 19.706 9.475 19.444C9.79 19.183 10.162 19.052 10.587 19.052C10.898 19.052 11.177 19.142 11.427 19.321C11.676 19.5 11.876 19.77 12.029 20.128L12.749 21.907C12.767 21.949 12.795 21.97 12.831 21.97C12.88 21.97 12.904 21.943 12.904 21.889V14.044C12.904 13.491 13.068 13.052 13.397 12.726C13.725 12.401 14.141 12.238 14.646 12.238C15.145 12.238 15.557 12.401 15.882 12.726C16.207 13.052 16.37 13.491 16.37 14.044V17.155C16.607 17.088 16.838 17.054 17.064 17.054C17.453 17.054 17.784 17.156 18.058 17.36C18.331 17.564 18.523 17.842 18.633 18.195C18.912 18.098 19.186 18.049 19.454 18.049C19.83 18.049 20.148 18.144 20.406 18.336C20.665 18.527 20.843 18.787 20.94 19.116C21.766 19.122 22.407 19.414 22.86 19.991C23.313 20.569 23.54 21.381 23.54 22.426V24.333C23.54 25.743 23.275 26.946 22.746 27.94C22.217 28.935 21.481 29.692 20.539 30.216C19.596 30.739 18.505 31 17.265 31Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M17.301 29.942C18.359 29.942 19.279 29.722 20.059 29.281C20.841 28.84 21.445 28.195 21.87 27.343C22.296 26.491 22.509 25.449 22.509 24.214V22.564C22.509 21.797 22.389 21.208 22.149 20.794C21.909 20.381 21.563 20.174 21.114 20.174V21.268C21.114 21.42 21.063 21.542 20.963 21.633C20.862 21.724 20.749 21.769 20.621 21.769C20.487 21.769 20.37 21.724 20.27 21.633C20.169 21.542 20.119 21.42 20.119 21.268V19.909C20.119 19.636 20.049 19.424 19.91 19.275C19.769 19.126 19.572 19.052 19.316 19.052C19.116 19.052 18.918 19.095 18.724 19.18V20.913C18.724 21.071 18.673 21.195 18.573 21.287C18.472 21.378 18.359 21.423 18.231 21.423C18.097 21.423 17.98 21.378 17.88 21.287C17.779 21.195 17.729 21.071 17.729 20.913V18.906C17.729 18.639 17.658 18.427 17.515 18.272C17.372 18.117 17.179 18.039 16.936 18.039C16.729 18.039 16.528 18.085 16.334 18.176V20.566C16.334 20.706 16.287 20.825 16.192 20.922C16.098 21.019 15.978 21.068 15.832 21.068C15.692 21.068 15.575 21.019 15.481 20.922C15.387 20.825 15.339 20.706 15.339 20.566V13.981C15.339 13.756 15.277 13.575 15.152 13.438C15.028 13.301 14.859 13.233 14.646 13.233C14.433 13.233 14.262 13.301 14.131 13.438C14 13.575 13.935 13.756 13.935 13.981V23.257C13.935 23.452 13.877 23.611 13.762 23.736C13.646 23.86 13.5 23.922 13.324 23.922C13.165 23.922 13.024 23.883 12.9 23.804C12.775 23.725 12.67 23.579 12.585 23.366L11.363 20.575C11.211 20.21 10.982 20.028 10.679 20.028C10.484 20.028 10.326 20.09 10.204 20.215C10.082 20.339 10.022 20.49 10.022 20.666C10.022 20.812 10.049 20.958 10.104 21.104L11.737 25.701C12.271 27.191 13.014 28.269 13.962 28.939C14.911 29.608 16.024 29.942 17.301 29.942Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/>"##,
};

static PTR_HAND_POINTING_SVG: &str = r##"<svg width="28" height="31" viewBox="0 0 28 31" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M17.301 29.942C18.359 29.942 19.279 29.722 20.059 29.281C20.841 28.84 21.445 28.195 21.87 27.343C22.296 26.491 22.509 25.449 22.509 24.214V22.564C22.509 21.797 22.389 21.208 22.149 20.794C21.909 20.381 21.563 20.174 21.114 20.174V21.268C21.114 21.42 21.063 21.542 20.963 21.633C20.862 21.724 20.749 21.769 20.621 21.769C20.487 21.769 20.37 21.724 20.27 21.633C20.169 21.542 20.119 21.42 20.119 21.268V19.909C20.119 19.636 20.049 19.424 19.91 19.275C19.769 19.126 19.572 19.052 19.316 19.052C19.116 19.052 18.918 19.095 18.724 19.18V20.913C18.724 21.071 18.673 21.195 18.573 21.287C18.472 21.378 18.359 21.423 18.231 21.423C18.097 21.423 17.98 21.378 17.88 21.287C17.779 21.195 17.729 21.071 17.729 20.913V18.906C17.729 18.639 17.658 18.427 17.515 18.272C17.372 18.117 17.179 18.039 16.936 18.039C16.729 18.039 16.528 18.085 16.334 18.176V20.566C16.334 20.706 16.287 20.825 16.192 20.922C16.098 21.019 15.978 21.068 15.832 21.068C15.692 21.068 15.575 21.019 15.481 20.922C15.387 20.825 15.339 20.706 15.339 20.566V13.981C15.339 13.756 15.277 13.575 15.152 13.438C15.028 13.301 14.859 13.233 14.646 13.233C14.433 13.233 14.262 13.301 14.131 13.438C14 13.575 13.935 13.756 13.935 13.981V23.257C13.935 23.452 13.877 23.611 13.762 23.736C13.646 23.86 13.5 23.922 13.324 23.922C13.165 23.922 13.024 23.883 12.9 23.804C12.775 23.725 12.67 23.579 12.585 23.366L11.363 20.575C11.211 20.21 10.982 20.028 10.679 20.028C10.484 20.028 10.326 20.09 10.204 20.215C10.082 20.339 10.022 20.49 10.022 20.666C10.022 20.812 10.049 20.958 10.104 21.104L11.737 25.701C12.271 27.191 13.014 28.269 13.962 28.939C14.911 29.608 16.024 29.942 17.301 29.942ZM17.265 31C15.707 31 14.383 30.583 13.292 29.751C12.2 28.918 11.366 27.68 10.788 26.038L9.155 21.432C9.106 21.287 9.069 21.135 9.041 20.976C9.014 20.818 9 20.675 9 20.548C9 20.073 9.158 19.706 9.475 19.444C9.79 19.183 10.162 19.052 10.587 19.052C10.898 19.052 11.177 19.142 11.427 19.321C11.676 19.5 11.876 19.77 12.029 20.128L12.749 21.907C12.767 21.949 12.795 21.97 12.831 21.97C12.88 21.97 12.904 21.943 12.904 21.889V14.044C12.904 13.491 13.068 13.052 13.397 12.726C13.725 12.401 14.141 12.238 14.646 12.238C15.145 12.238 15.557 12.401 15.882 12.726C16.207 13.052 16.37 13.491 16.37 14.044V17.155C16.607 17.088 16.838 17.054 17.064 17.054C17.453 17.054 17.784 17.156 18.058 17.36C18.331 17.564 18.523 17.842 18.633 18.195C18.912 18.098 19.186 18.049 19.454 18.049C19.83 18.049 20.148 18.144 20.406 18.336C20.665 18.527 20.843 18.787 20.94 19.116C21.766 19.122 22.407 19.414 22.86 19.991C23.313 20.569 23.54 21.381 23.54 22.426V24.333C23.54 25.743 23.275 26.946 22.746 27.94C22.217 28.935 21.481 29.692 20.539 30.216C19.596 30.739 18.505 31 17.265 31Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M17.301 29.942C18.359 29.942 19.279 29.722 20.059 29.281C20.841 28.84 21.445 28.195 21.87 27.343C22.296 26.491 22.509 25.449 22.509 24.214V22.564C22.509 21.797 22.389 21.208 22.149 20.794C21.909 20.381 21.563 20.174 21.114 20.174V21.268C21.114 21.42 21.063 21.542 20.963 21.633C20.862 21.724 20.749 21.769 20.621 21.769C20.487 21.769 20.37 21.724 20.27 21.633C20.169 21.542 20.119 21.42 20.119 21.268V19.909C20.119 19.636 20.049 19.424 19.91 19.275C19.769 19.126 19.572 19.052 19.316 19.052C19.116 19.052 18.918 19.095 18.724 19.18V20.913C18.724 21.071 18.673 21.195 18.573 21.287C18.472 21.378 18.359 21.423 18.231 21.423C18.097 21.423 17.98 21.378 17.88 21.287C17.779 21.195 17.729 21.071 17.729 20.913V18.906C17.729 18.639 17.658 18.427 17.515 18.272C17.372 18.117 17.179 18.039 16.936 18.039C16.729 18.039 16.528 18.085 16.334 18.176V20.566C16.334 20.706 16.287 20.825 16.192 20.922C16.098 21.019 15.978 21.068 15.832 21.068C15.692 21.068 15.575 21.019 15.481 20.922C15.387 20.825 15.339 20.706 15.339 20.566V13.981C15.339 13.756 15.277 13.575 15.152 13.438C15.028 13.301 14.859 13.233 14.646 13.233C14.433 13.233 14.262 13.301 14.131 13.438C14 13.575 13.935 13.756 13.935 13.981V23.257C13.935 23.452 13.877 23.611 13.762 23.736C13.646 23.86 13.5 23.922 13.324 23.922C13.165 23.922 13.024 23.883 12.9 23.804C12.775 23.725 12.67 23.579 12.585 23.366L11.363 20.575C11.211 20.21 10.982 20.028 10.679 20.028C10.484 20.028 10.326 20.09 10.204 20.215C10.082 20.339 10.022 20.49 10.022 20.666C10.022 20.812 10.049 20.958 10.104 21.104L11.737 25.701C12.271 27.191 13.014 28.269 13.962 28.939C14.911 29.608 16.024 29.942 17.301 29.942Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/></svg>"##;

static PTR_HAND_OPEN: Icon = Icon {
    name: "ptr-hand-open",
    view: 28.0,
    body: r##"<path d="M15.5907 21.4186C14.6577 21.4186 13.8037 21.2506 13.0527 20.9196C12.2957 20.5856 11.6147 20.0696 11.0297 19.3876C10.4597 18.7226 9.95574 17.8716 9.53074 16.8596L7.61874 12.1546C7.47774 11.8136 7.46174 11.4866 7.57174 11.1866C7.69174 10.8636 7.92974 10.6346 8.26174 10.5236C8.38174 10.4806 8.51574 10.4556 8.64874 10.4556C8.81274 10.4556 8.97174 10.4926 9.12274 10.5656C9.37274 10.6876 9.57974 10.9046 9.73874 11.2116L11.3257 14.0706C11.4297 14.2506 11.5077 14.3166 11.5357 14.3366C11.5787 14.3656 11.6207 14.3776 11.6767 14.3776C11.7437 14.3776 11.7847 14.3586 11.8307 14.3066C11.8497 14.2846 11.8777 14.1896 11.8427 13.9836L10.7407 6.9466C10.6647 6.5056 10.7987 6.1986 10.9257 6.0206C11.1067 5.7656 11.3657 5.6026 11.6737 5.5486C11.7517 5.5386 11.8057 5.5346 11.8597 5.5346C12.1097 5.5346 12.3427 5.6086 12.5507 5.7526C12.8107 5.9326 12.9817 6.2066 13.0437 6.5456L14.1317 11.6776L14.1917 5.6486C14.1917 5.3076 14.3047 5.0056 14.5207 4.7776C14.7427 4.5416 15.0407 4.4166 15.3797 4.4166C15.7217 4.4166 16.0237 4.5376 16.2527 4.7676C16.4827 4.9966 16.6037 5.3026 16.6037 5.6516L16.5687 11.7016L17.5157 6.4556C17.5637 6.1296 17.7267 5.8486 17.9837 5.6576C18.1907 5.5036 18.4217 5.4256 18.6707 5.4256C18.7367 5.4256 18.8037 5.43159 18.8717 5.4426C19.1957 5.49259 19.4727 5.6556 19.6627 5.9116C19.7987 6.0936 19.9447 6.4066 19.8647 6.8606L18.9987 12.1766L20.2197 8.7096C20.3197 8.3946 20.4927 8.1486 20.7297 7.9916C20.9247 7.8616 21.1407 7.7956 21.3717 7.7956C21.4277 7.7956 21.4837 7.7996 21.5407 7.8076C21.8707 7.8646 22.1277 8.02859 22.3017 8.28559C22.4697 8.53559 22.5297 8.83359 22.4807 9.16959L21.3417 15.7446C21.0217 17.5926 20.4067 19.0076 19.5137 19.9506C18.5927 20.9246 17.2727 21.4186 15.5907 21.4186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20.8523 15.66L21.9893 9.097C22.0203 8.886 21.9873 8.708 21.8893 8.564C21.7923 8.419 21.6533 8.331 21.4733 8.3C21.3013 8.276 21.1453 8.312 21.0053 8.405C20.8643 8.499 20.7583 8.655 20.6883 8.874L19.4933 12.273C19.4383 12.422 19.3623 12.527 19.2643 12.589C19.1673 12.652 19.0513 12.672 18.9193 12.648C18.7943 12.625 18.6903 12.56 18.6083 12.455C18.5263 12.349 18.4933 12.23 18.5083 12.097L19.3763 6.776C19.4153 6.55 19.3783 6.36 19.2643 6.208C19.1513 6.056 18.9933 5.964 18.7903 5.933C18.6023 5.901 18.4323 5.942 18.2803 6.056C18.1283 6.169 18.0363 6.331 18.0053 6.542L17.0673 11.851C17.0443 11.984 16.9833 12.087 16.8853 12.161C16.7883 12.236 16.6693 12.261 16.5283 12.238C16.3723 12.214 16.2573 12.155 16.1823 12.062C16.1083 11.968 16.0713 11.847 16.0713 11.698L16.1063 5.651C16.1063 5.433 16.0383 5.255 15.9013 5.118C15.7643 4.982 15.5903 4.913 15.3803 4.913C15.1763 4.913 15.0103 4.982 14.8823 5.118C14.7533 5.255 14.6883 5.433 14.6883 5.651L14.6533 11.745C14.6533 11.886 14.6043 12.003 14.5073 12.097C14.4093 12.191 14.2943 12.238 14.1613 12.238C14.0283 12.238 13.9173 12.196 13.8273 12.114C13.7373 12.032 13.6763 11.921 13.6453 11.78L12.5553 6.636C12.5163 6.425 12.4213 6.267 12.2683 6.161C12.1163 6.056 11.9463 6.015 11.7583 6.038C11.5793 6.069 11.4363 6.159 11.3313 6.308C11.2253 6.456 11.1923 6.644 11.2313 6.87L12.3333 13.902C12.3873 14.23 12.3443 14.474 12.2043 14.634C12.0633 14.795 11.8873 14.875 11.6763 14.875C11.5203 14.875 11.3803 14.832 11.2553 14.746C11.1303 14.66 11.0083 14.515 10.8913 14.312L9.29826 11.441C9.18826 11.23 9.05727 11.087 8.90527 11.013C8.75327 10.939 8.59027 10.933 8.41927 10.995C8.23127 11.058 8.10426 11.179 8.03826 11.359C7.97126 11.538 7.98526 11.741 8.07926 11.968L9.98926 16.668C10.3953 17.636 10.8683 18.435 11.4073 19.064C11.9463 19.693 12.5613 20.16 13.2533 20.464C13.9443 20.769 14.7233 20.921 15.5903 20.921C17.1373 20.921 18.3253 20.484 19.1533 19.609C19.9813 18.734 20.5483 17.418 20.8523 15.66ZM9.02826 17.007L7.16526 12.414C7.03226 12.085 6.97926 11.773 7.00726 11.476C7.03426 11.179 7.12826 10.921 7.28826 10.702C7.44826 10.484 7.64926 10.312 7.89126 10.187C8.13326 10.069 8.39726 10.015 8.68226 10.023C8.96726 10.03 9.24326 10.112 9.50826 10.269C9.77426 10.425 9.99727 10.663 10.1763 10.984L11.1023 12.754C11.1263 12.8 11.1573 12.82 11.1963 12.812C11.2353 12.804 11.2513 12.773 11.2433 12.718L10.2473 7.046C10.1763 6.679 10.1923 6.351 10.2943 6.062C10.3953 5.773 10.5593 5.538 10.7863 5.359C11.0123 5.179 11.2743 5.066 11.5713 5.019C11.8683 4.972 12.1533 5.001 12.4263 5.107C12.7003 5.212 12.9343 5.386 13.1303 5.628C13.3253 5.87 13.4623 6.171 13.5403 6.53L13.6803 7.292V5.651C13.6803 5.136 13.8413 4.714 14.1613 4.386C14.4813 4.058 14.8873 3.894 15.3803 3.894C15.8953 3.894 16.3113 4.062 16.6283 4.398C16.9443 4.734 17.1023 5.167 17.1023 5.698L17.0793 6.202C17.1883 5.734 17.4173 5.384 17.7643 5.153C18.1123 4.923 18.5013 4.843 18.9303 4.913C19.2273 4.96 19.4913 5.073 19.7213 5.253C19.9523 5.433 20.1243 5.665 20.2373 5.95C20.3503 6.235 20.3833 6.562 20.3373 6.929L20.2373 7.85652C20.2179 7.76817 20.3253 7.65233 20.5593 7.509C20.9113 7.294 21.2983 7.222 21.7193 7.292C21.9933 7.347 22.2333 7.458 22.4403 7.626C22.6473 7.794 22.7993 8.019 22.8973 8.3C22.9953 8.581 23.0123 8.901 22.9503 9.261L21.8953 15.765C21.5673 17.789 20.8833 19.334 19.8443 20.4C18.8053 21.466 17.3763 22 15.5553 22C14.0163 22 12.7163 21.58 11.6533 20.74C10.5903 19.9 9.71526 18.656 9.02826 17.007Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_HAND_OPEN_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M15.5907 21.4186C14.6577 21.4186 13.8037 21.2506 13.0527 20.9196C12.2957 20.5856 11.6147 20.0696 11.0297 19.3876C10.4597 18.7226 9.95574 17.8716 9.53074 16.8596L7.61874 12.1546C7.47774 11.8136 7.46174 11.4866 7.57174 11.1866C7.69174 10.8636 7.92974 10.6346 8.26174 10.5236C8.38174 10.4806 8.51574 10.4556 8.64874 10.4556C8.81274 10.4556 8.97174 10.4926 9.12274 10.5656C9.37274 10.6876 9.57974 10.9046 9.73874 11.2116L11.3257 14.0706C11.4297 14.2506 11.5077 14.3166 11.5357 14.3366C11.5787 14.3656 11.6207 14.3776 11.6767 14.3776C11.7437 14.3776 11.7847 14.3586 11.8307 14.3066C11.8497 14.2846 11.8777 14.1896 11.8427 13.9836L10.7407 6.9466C10.6647 6.5056 10.7987 6.1986 10.9257 6.0206C11.1067 5.7656 11.3657 5.6026 11.6737 5.5486C11.7517 5.5386 11.8057 5.5346 11.8597 5.5346C12.1097 5.5346 12.3427 5.6086 12.5507 5.7526C12.8107 5.9326 12.9817 6.2066 13.0437 6.5456L14.1317 11.6776L14.1917 5.6486C14.1917 5.3076 14.3047 5.0056 14.5207 4.7776C14.7427 4.5416 15.0407 4.4166 15.3797 4.4166C15.7217 4.4166 16.0237 4.5376 16.2527 4.7676C16.4827 4.9966 16.6037 5.3026 16.6037 5.6516L16.5687 11.7016L17.5157 6.4556C17.5637 6.1296 17.7267 5.8486 17.9837 5.6576C18.1907 5.5036 18.4217 5.4256 18.6707 5.4256C18.7367 5.4256 18.8037 5.43159 18.8717 5.4426C19.1957 5.49259 19.4727 5.6556 19.6627 5.9116C19.7987 6.0936 19.9447 6.4066 19.8647 6.8606L18.9987 12.1766L20.2197 8.7096C20.3197 8.3946 20.4927 8.1486 20.7297 7.9916C20.9247 7.8616 21.1407 7.7956 21.3717 7.7956C21.4277 7.7956 21.4837 7.7996 21.5407 7.8076C21.8707 7.8646 22.1277 8.02859 22.3017 8.28559C22.4697 8.53559 22.5297 8.83359 22.4807 9.16959L21.3417 15.7446C21.0217 17.5926 20.4067 19.0076 19.5137 19.9506C18.5927 20.9246 17.2727 21.4186 15.5907 21.4186Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20.8523 15.66L21.9893 9.097C22.0203 8.886 21.9873 8.708 21.8893 8.564C21.7923 8.419 21.6533 8.331 21.4733 8.3C21.3013 8.276 21.1453 8.312 21.0053 8.405C20.8643 8.499 20.7583 8.655 20.6883 8.874L19.4933 12.273C19.4383 12.422 19.3623 12.527 19.2643 12.589C19.1673 12.652 19.0513 12.672 18.9193 12.648C18.7943 12.625 18.6903 12.56 18.6083 12.455C18.5263 12.349 18.4933 12.23 18.5083 12.097L19.3763 6.776C19.4153 6.55 19.3783 6.36 19.2643 6.208C19.1513 6.056 18.9933 5.964 18.7903 5.933C18.6023 5.901 18.4323 5.942 18.2803 6.056C18.1283 6.169 18.0363 6.331 18.0053 6.542L17.0673 11.851C17.0443 11.984 16.9833 12.087 16.8853 12.161C16.7883 12.236 16.6693 12.261 16.5283 12.238C16.3723 12.214 16.2573 12.155 16.1823 12.062C16.1083 11.968 16.0713 11.847 16.0713 11.698L16.1063 5.651C16.1063 5.433 16.0383 5.255 15.9013 5.118C15.7643 4.982 15.5903 4.913 15.3803 4.913C15.1763 4.913 15.0103 4.982 14.8823 5.118C14.7533 5.255 14.6883 5.433 14.6883 5.651L14.6533 11.745C14.6533 11.886 14.6043 12.003 14.5073 12.097C14.4093 12.191 14.2943 12.238 14.1613 12.238C14.0283 12.238 13.9173 12.196 13.8273 12.114C13.7373 12.032 13.6763 11.921 13.6453 11.78L12.5553 6.636C12.5163 6.425 12.4213 6.267 12.2683 6.161C12.1163 6.056 11.9463 6.015 11.7583 6.038C11.5793 6.069 11.4363 6.159 11.3313 6.308C11.2253 6.456 11.1923 6.644 11.2313 6.87L12.3333 13.902C12.3873 14.23 12.3443 14.474 12.2043 14.634C12.0633 14.795 11.8873 14.875 11.6763 14.875C11.5203 14.875 11.3803 14.832 11.2553 14.746C11.1303 14.66 11.0083 14.515 10.8913 14.312L9.29826 11.441C9.18826 11.23 9.05727 11.087 8.90527 11.013C8.75327 10.939 8.59027 10.933 8.41927 10.995C8.23127 11.058 8.10426 11.179 8.03826 11.359C7.97126 11.538 7.98526 11.741 8.07926 11.968L9.98926 16.668C10.3953 17.636 10.8683 18.435 11.4073 19.064C11.9463 19.693 12.5613 20.16 13.2533 20.464C13.9443 20.769 14.7233 20.921 15.5903 20.921C17.1373 20.921 18.3253 20.484 19.1533 19.609C19.9813 18.734 20.5483 17.418 20.8523 15.66ZM9.02826 17.007L7.16526 12.414C7.03226 12.085 6.97926 11.773 7.00726 11.476C7.03426 11.179 7.12826 10.921 7.28826 10.702C7.44826 10.484 7.64926 10.312 7.89126 10.187C8.13326 10.069 8.39726 10.015 8.68226 10.023C8.96726 10.03 9.24326 10.112 9.50826 10.269C9.77426 10.425 9.99727 10.663 10.1763 10.984L11.1023 12.754C11.1263 12.8 11.1573 12.82 11.1963 12.812C11.2353 12.804 11.2513 12.773 11.2433 12.718L10.2473 7.046C10.1763 6.679 10.1923 6.351 10.2943 6.062C10.3953 5.773 10.5593 5.538 10.7863 5.359C11.0123 5.179 11.2743 5.066 11.5713 5.019C11.8683 4.972 12.1533 5.001 12.4263 5.107C12.7003 5.212 12.9343 5.386 13.1303 5.628C13.3253 5.87 13.4623 6.171 13.5403 6.53L13.6803 7.292V5.651C13.6803 5.136 13.8413 4.714 14.1613 4.386C14.4813 4.058 14.8873 3.894 15.3803 3.894C15.8953 3.894 16.3113 4.062 16.6283 4.398C16.9443 4.734 17.1023 5.167 17.1023 5.698L17.0793 6.202C17.1883 5.734 17.4173 5.384 17.7643 5.153C18.1123 4.923 18.5013 4.843 18.9303 4.913C19.2273 4.96 19.4913 5.073 19.7213 5.253C19.9523 5.433 20.1243 5.665 20.2373 5.95C20.3503 6.235 20.3833 6.562 20.3373 6.929L20.2373 7.85652C20.2179 7.76817 20.3253 7.65233 20.5593 7.509C20.9113 7.294 21.2983 7.222 21.7193 7.292C21.9933 7.347 22.2333 7.458 22.4403 7.626C22.6473 7.794 22.7993 8.019 22.8973 8.3C22.9953 8.581 23.0123 8.901 22.9503 9.261L21.8953 15.765C21.5673 17.789 20.8833 19.334 19.8443 20.4C18.8053 21.466 17.3763 22 15.5553 22C14.0163 22 12.7163 21.58 11.6533 20.74C10.5903 19.9 9.71526 18.656 9.02826 17.007Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_HAND_GRABBING: Icon = Icon {
    name: "ptr-hand-grabbing",
    view: 28.0,
    body: r##"<path d="M21.7191 11.556C21.3671 11.299 20.9751 11.199 20.5421 11.258C20.3341 11.286 20.1621 11.347 20.0191 11.432C20.0241 11.273 20.0121 11.122 19.9761 10.98C19.9011 10.683 19.7611 10.439 19.5561 10.247C19.3511 10.055 19.1051 9.917 18.8181 9.832C18.5581 9.754 18.2931 9.731 18.0231 9.764C17.7521 9.797 17.5101 9.889 17.2951 10.042C17.2251 10.092 17.1731 10.156 17.1171 10.217C17.0781 10.148 17.0421 10.077 16.9871 10.013C16.8211 9.821 16.6101 9.673 16.3531 9.569C16.0961 9.465 15.8231 9.412 15.5371 9.412C15.2441 9.412 14.9681 9.465 14.7121 9.569C14.4551 9.673 14.2431 9.821 14.0771 10.013C14.0231 10.075 13.9891 10.145 13.9491 10.213C13.9121 10.171 13.8811 10.123 13.8381 10.086C13.6621 9.936 13.4551 9.834 13.2171 9.778C12.9801 9.723 12.7411 9.715 12.5001 9.754C12.1941 9.799 11.9191 9.914 11.6741 10.096C11.4301 10.278 11.2501 10.524 11.1321 10.833C11.0231 11.122 11.0101 11.464 11.0771 11.847C10.5071 11.777 9.97714 11.943 9.49214 12.356C8.99114 12.783 8.74314 13.455 8.75014 14.373C8.75614 15.857 9.03814 17.175 9.59414 18.328C10.1511 19.48 10.9341 20.381 11.9431 21.028C12.9521 21.676 14.1211 22 15.4491 22C16.6601 22 17.6951 21.787 18.5551 21.36C19.4141 20.934 20.1101 20.317 20.6401 19.509C21.1701 18.703 21.5561 17.703 21.7971 16.511C21.9271 15.881 22.0291 15.261 22.1051 14.656C22.1801 14.05 22.2241 13.41 22.2361 12.732C22.2431 12.205 22.0701 11.813 21.7191 11.556Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M11.2634 12.9171L11.5094 14.1871C11.5554 14.4281 11.6754 14.5821 11.8704 14.6461C12.0664 14.7121 12.2434 14.6801 12.4034 14.5531C12.5624 14.4261 12.6164 14.2461 12.5644 14.0111L12.0564 11.5801C11.9974 11.3261 12.0714 11.1211 12.2764 10.9651C12.4814 10.8091 12.7084 10.7501 12.9594 10.7891C13.2104 10.8281 13.3714 10.9751 13.4434 11.2291L13.5894 11.7561C13.6414 11.9581 13.7634 12.0851 13.9554 12.1371C14.1484 12.1891 14.3314 12.1661 14.5074 12.0691C14.6834 11.9711 14.7714 11.8281 14.7714 11.6391V10.9651C14.7714 10.7891 14.8444 10.6481 14.9914 10.5401C15.1374 10.4331 15.3154 10.3791 15.5234 10.3791C15.7254 10.3791 15.8994 10.4331 16.0464 10.5401C16.1924 10.6481 16.2654 10.7891 16.2654 10.9651V11.6391C16.2654 11.8211 16.3534 11.9631 16.5294 12.0641C16.7054 12.1651 16.8884 12.1891 17.0814 12.1371C17.2734 12.0851 17.3954 11.9581 17.4474 11.7561L17.6034 11.2091C17.6694 10.9681 17.8254 10.8281 18.0724 10.7891C18.3194 10.7501 18.5464 10.8091 18.7514 10.9651C18.9564 11.1211 19.0324 11.3261 18.9804 11.5801L18.8244 12.4591C18.7784 12.6931 18.8244 12.8761 18.9614 13.0061C19.0974 13.1361 19.2634 13.1981 19.4594 13.1911C19.6544 13.1851 19.8014 13.1131 19.8984 12.9761L20.1524 12.5661C20.2434 12.4291 20.3794 12.3501 20.5574 12.3271C20.7364 12.3041 20.8974 12.3411 21.0414 12.4391C21.1844 12.5371 21.2564 12.6771 21.2564 12.8591C21.2564 13.4001 21.2174 13.9181 21.1384 14.4121C21.0604 14.9071 20.9464 15.4761 20.7974 16.1211L20.7384 16.3941C20.5114 17.4101 20.1844 18.2471 19.7624 18.9041C19.3394 19.5621 18.7774 20.0581 18.0774 20.3931C17.3774 20.7291 16.5124 20.8961 15.4844 20.8961C14.3444 20.8961 13.3454 20.6171 12.4864 20.0561C11.6264 19.4971 10.9654 18.7171 10.5034 17.7171C10.0414 16.7181 9.81042 15.5811 9.81042 14.3041C9.81042 13.8491 9.90943 13.4991 10.1084 13.2551C10.3064 13.0101 10.5444 12.8781 10.8214 12.8541C10.9844 12.8411 11.1284 12.8681 11.2634 12.9171Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/>"##,
};

static PTR_HAND_GRABBING_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M21.7191 11.556C21.3671 11.299 20.9751 11.199 20.5421 11.258C20.3341 11.286 20.1621 11.347 20.0191 11.432C20.0241 11.273 20.0121 11.122 19.9761 10.98C19.9011 10.683 19.7611 10.439 19.5561 10.247C19.3511 10.055 19.1051 9.917 18.8181 9.832C18.5581 9.754 18.2931 9.731 18.0231 9.764C17.7521 9.797 17.5101 9.889 17.2951 10.042C17.2251 10.092 17.1731 10.156 17.1171 10.217C17.0781 10.148 17.0421 10.077 16.9871 10.013C16.8211 9.821 16.6101 9.673 16.3531 9.569C16.0961 9.465 15.8231 9.412 15.5371 9.412C15.2441 9.412 14.9681 9.465 14.7121 9.569C14.4551 9.673 14.2431 9.821 14.0771 10.013C14.0231 10.075 13.9891 10.145 13.9491 10.213C13.9121 10.171 13.8811 10.123 13.8381 10.086C13.6621 9.936 13.4551 9.834 13.2171 9.778C12.9801 9.723 12.7411 9.715 12.5001 9.754C12.1941 9.799 11.9191 9.914 11.6741 10.096C11.4301 10.278 11.2501 10.524 11.1321 10.833C11.0231 11.122 11.0101 11.464 11.0771 11.847C10.5071 11.777 9.97714 11.943 9.49214 12.356C8.99114 12.783 8.74314 13.455 8.75014 14.373C8.75614 15.857 9.03814 17.175 9.59414 18.328C10.1511 19.48 10.9341 20.381 11.9431 21.028C12.9521 21.676 14.1211 22 15.4491 22C16.6601 22 17.6951 21.787 18.5551 21.36C19.4141 20.934 20.1101 20.317 20.6401 19.509C21.1701 18.703 21.5561 17.703 21.7971 16.511C21.9271 15.881 22.0291 15.261 22.1051 14.656C22.1801 14.05 22.2241 13.41 22.2361 12.732C22.2431 12.205 22.0701 11.813 21.7191 11.556Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M11.2634 12.9171L11.5094 14.1871C11.5554 14.4281 11.6754 14.5821 11.8704 14.6461C12.0664 14.7121 12.2434 14.6801 12.4034 14.5531C12.5624 14.4261 12.6164 14.2461 12.5644 14.0111L12.0564 11.5801C11.9974 11.3261 12.0714 11.1211 12.2764 10.9651C12.4814 10.8091 12.7084 10.7501 12.9594 10.7891C13.2104 10.8281 13.3714 10.9751 13.4434 11.2291L13.5894 11.7561C13.6414 11.9581 13.7634 12.0851 13.9554 12.1371C14.1484 12.1891 14.3314 12.1661 14.5074 12.0691C14.6834 11.9711 14.7714 11.8281 14.7714 11.6391V10.9651C14.7714 10.7891 14.8444 10.6481 14.9914 10.5401C15.1374 10.4331 15.3154 10.3791 15.5234 10.3791C15.7254 10.3791 15.8994 10.4331 16.0464 10.5401C16.1924 10.6481 16.2654 10.7891 16.2654 10.9651V11.6391C16.2654 11.8211 16.3534 11.9631 16.5294 12.0641C16.7054 12.1651 16.8884 12.1891 17.0814 12.1371C17.2734 12.0851 17.3954 11.9581 17.4474 11.7561L17.6034 11.2091C17.6694 10.9681 17.8254 10.8281 18.0724 10.7891C18.3194 10.7501 18.5464 10.8091 18.7514 10.9651C18.9564 11.1211 19.0324 11.3261 18.9804 11.5801L18.8244 12.4591C18.7784 12.6931 18.8244 12.8761 18.9614 13.0061C19.0974 13.1361 19.2634 13.1981 19.4594 13.1911C19.6544 13.1851 19.8014 13.1131 19.8984 12.9761L20.1524 12.5661C20.2434 12.4291 20.3794 12.3501 20.5574 12.3271C20.7364 12.3041 20.8974 12.3411 21.0414 12.4391C21.1844 12.5371 21.2564 12.6771 21.2564 12.8591C21.2564 13.4001 21.2174 13.9181 21.1384 14.4121C21.0604 14.9071 20.9464 15.4761 20.7974 16.1211L20.7384 16.3941C20.5114 17.4101 20.1844 18.2471 19.7624 18.9041C19.3394 19.5621 18.7774 20.0581 18.0774 20.3931C17.3774 20.7291 16.5124 20.8961 15.4844 20.8961C14.3444 20.8961 13.3454 20.6171 12.4864 20.0561C11.6264 19.4971 10.9654 18.7171 10.5034 17.7171C10.0414 16.7181 9.81042 15.5811 9.81042 14.3041C9.81042 13.8491 9.90943 13.4991 10.1084 13.2551C10.3064 13.0101 10.5444 12.8781 10.8214 12.8541C10.9844 12.8411 11.1284 12.8681 11.2634 12.9171Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/></svg>"##;

static PTR_TEXT_CURSOR: Icon = Icon {
    name: "ptr-text-cursor",
    view: 28.0,
    body: r##"<path d="M18.315 5.5046C18.315 6.2486 17.759 6.8886 17.023 6.9936C16.431 7.0786 15.984 7.5956 15.984 8.1956V18.4256C15.984 19.0266 16.43 19.5436 17.021 19.6286C17.756 19.7326 18.312 20.3736 18.312 21.1176C18.309 21.5606 18.118 21.9736 17.787 22.2566C17.458 22.5396 17.021 22.6676 16.59 22.6036C15.807 22.4916 15.078 22.1606 14.481 21.6586C13.883 22.1606 13.154 22.4916 12.367 22.6046C11.94 22.6676 11.504 22.5406 11.173 22.2566C10.842 21.9696 10.653 21.5576 10.65 21.1246C10.65 20.3736 11.206 19.7326 11.942 19.6276C12.536 19.5426 12.984 19.0256 12.984 18.4256V8.1956C12.984 7.5956 12.537 7.0786 11.944 6.9936C11.209 6.8886 10.654 6.2486 10.654 5.5046C10.655 5.0646 10.846 4.6506 11.177 4.3656C11.447 4.1326 11.796 4.0016 12.158 4.0016H12.239L12.39 4.0206C13.164 4.1316 13.889 4.4616 14.484 4.9636C15.083 4.4616 15.812 4.1296 16.598 4.0176C17.013 3.9506 17.455 4.0766 17.792 4.3656C18.123 4.6526 18.312 5.0646 18.315 5.4976V5.5016V5.5046Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M12.087 6.00285C13.169 6.15785 13.985 7.10085 13.985 8.19485V18.4249C13.985 19.5189 13.167 20.4619 12.083 20.6169C11.836 20.6519 11.65 20.8669 11.65 21.1169C11.651 21.2629 11.714 21.4009 11.824 21.4969C11.935 21.5909 12.08 21.6349 12.226 21.6139C13.148 21.4819 13.978 20.9429 14.481 20.1599C14.985 20.9429 15.814 21.4819 16.737 21.6139C16.879 21.6349 17.027 21.5909 17.137 21.4959C17.248 21.4009 17.311 21.2629 17.312 21.1169C17.312 20.8669 17.126 20.6519 16.879 20.6169C15.799 20.4619 14.985 19.5199 14.985 18.4249V8.19485C14.985 7.10085 15.801 6.15785 16.883 6.00285C17.13 5.96785 17.316 5.75285 17.316 5.50285C17.315 5.35785 17.251 5.21885 17.141 5.12285C17.03 5.02885 16.885 4.98285 16.74 5.00585C15.818 5.13885 14.988 5.67685 14.484 6.45985C13.98 5.67685 13.151 5.13885 12.229 5.00585C12.206 5.00285 12.182 5.00085 12.158 5.00085C12.038 5.00085 11.921 5.04385 11.829 5.12285C11.718 5.21885 11.655 5.35685 11.654 5.50385C11.654 5.75285 11.84 5.96785 12.087 6.00285Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_TEXT_CURSOR_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M18.315 5.5046C18.315 6.2486 17.759 6.8886 17.023 6.9936C16.431 7.0786 15.984 7.5956 15.984 8.1956V18.4256C15.984 19.0266 16.43 19.5436 17.021 19.6286C17.756 19.7326 18.312 20.3736 18.312 21.1176C18.309 21.5606 18.118 21.9736 17.787 22.2566C17.458 22.5396 17.021 22.6676 16.59 22.6036C15.807 22.4916 15.078 22.1606 14.481 21.6586C13.883 22.1606 13.154 22.4916 12.367 22.6046C11.94 22.6676 11.504 22.5406 11.173 22.2566C10.842 21.9696 10.653 21.5576 10.65 21.1246C10.65 20.3736 11.206 19.7326 11.942 19.6276C12.536 19.5426 12.984 19.0256 12.984 18.4256V8.1956C12.984 7.5956 12.537 7.0786 11.944 6.9936C11.209 6.8886 10.654 6.2486 10.654 5.5046C10.655 5.0646 10.846 4.6506 11.177 4.3656C11.447 4.1326 11.796 4.0016 12.158 4.0016H12.239L12.39 4.0206C13.164 4.1316 13.889 4.4616 14.484 4.9636C15.083 4.4616 15.812 4.1296 16.598 4.0176C17.013 3.9506 17.455 4.0766 17.792 4.3656C18.123 4.6526 18.312 5.0646 18.315 5.4976V5.5016V5.5046Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M12.087 6.00285C13.169 6.15785 13.985 7.10085 13.985 8.19485V18.4249C13.985 19.5189 13.167 20.4619 12.083 20.6169C11.836 20.6519 11.65 20.8669 11.65 21.1169C11.651 21.2629 11.714 21.4009 11.824 21.4969C11.935 21.5909 12.08 21.6349 12.226 21.6139C13.148 21.4819 13.978 20.9429 14.481 20.1599C14.985 20.9429 15.814 21.4819 16.737 21.6139C16.879 21.6349 17.027 21.5909 17.137 21.4959C17.248 21.4009 17.311 21.2629 17.312 21.1169C17.312 20.8669 17.126 20.6519 16.879 20.6169C15.799 20.4619 14.985 19.5199 14.985 18.4249V8.19485C14.985 7.10085 15.801 6.15785 16.883 6.00285C17.13 5.96785 17.316 5.75285 17.316 5.50285C17.315 5.35785 17.251 5.21885 17.141 5.12285C17.03 5.02885 16.885 4.98285 16.74 5.00585C15.818 5.13885 14.988 5.67685 14.484 6.45985C13.98 5.67685 13.151 5.13885 12.229 5.00585C12.206 5.00285 12.182 5.00085 12.158 5.00085C12.038 5.00085 11.921 5.04385 11.829 5.12285C11.718 5.21885 11.655 5.35685 11.654 5.50385C11.654 5.75285 11.84 5.96785 12.087 6.00285Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_CROSS: Icon = Icon {
    name: "ptr-cross",
    view: 28.0,
    body: r##"<path d="M14.5 7C15.328 7 16 7.672 16 8.5V13H20.5C21.2793 13 21.9204 13.5953 21.9931 14.3556L22 14.5C22 15.328 21.328 16 20.5 16H16V20.5C16 21.2793 15.4047 21.9204 14.6444 21.9931L14.5 22C13.672 22 13 21.328 13 20.5V16H8.5C7.72071 16 7.0796 15.4047 7.00687 14.6444L7 14.5C7 13.672 7.672 13 8.5 13H13V8.5C13 7.72071 13.5953 7.0796 14.3556 7.00687L14.5 7Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.5 8C14.776 8 15 8.224 15 8.5V14H20.5C20.7453 14 20.9496 14.177 20.9919 14.4102L21 14.5C21 14.776 20.776 15 20.5 15H15V20.5C15 20.7453 14.823 20.9496 14.5898 20.9919L14.5 21C14.224 21 14 20.776 14 20.5V15H8.5C8.25467 15 8.05042 14.823 8.00806 14.5898L8 14.5C8 14.224 8.224 14 8.5 14H14V8.5C14 8.25467 14.177 8.05042 14.4102 8.00806L14.5 8Z" fill-rule="evenodd" clip-rule="evenodd" fill="#232020"/>"##,
};

static PTR_CROSS_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14.5 7C15.328 7 16 7.672 16 8.5V13H20.5C21.2793 13 21.9204 13.5953 21.9931 14.3556L22 14.5C22 15.328 21.328 16 20.5 16H16V20.5C16 21.2793 15.4047 21.9204 14.6444 21.9931L14.5 22C13.672 22 13 21.328 13 20.5V16H8.5C7.72071 16 7.0796 15.4047 7.00687 14.6444L7 14.5C7 13.672 7.672 13 8.5 13H13V8.5C13 7.72071 13.5953 7.0796 14.3556 7.00687L14.5 7Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.5 8C14.776 8 15 8.224 15 8.5V14H20.5C20.7453 14 20.9496 14.177 20.9919 14.4102L21 14.5C21 14.776 20.776 15 20.5 15H15V20.5C15 20.7453 14.823 20.9496 14.5898 20.9919L14.5 21C14.224 21 14 20.776 14 20.5V15H8.5C8.25467 15 8.05042 14.823 8.00806 14.5898L8 14.5C8 14.224 8.224 14 8.5 14H14V8.5C14 8.25467 14.177 8.05042 14.4102 8.00806L14.5 8Z" fill-rule="evenodd" clip-rule="evenodd" fill="#232020"/></svg>"##;

static PTR_MOVE: Icon = Icon {
    name: "ptr-move",
    view: 28.0,
    body: r##"<path d="M14.0764 6.5093C14.5864 5.9993 15.4134 5.9993 15.9234 6.5093L23.4904 14.0763C24.0004 14.5863 24.0004 15.4133 23.4904 15.9233L15.9234 23.4903C15.4134 24.0003 14.5864 24.0003 14.0764 23.4903L6.50939 15.9233C5.99939 15.4133 5.99939 14.5863 6.50939 14.0763L14.0764 6.5093Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M11.0004 17.8444C11.0004 18.2704 10.4844 18.4844 10.1824 18.1824L7.4064 15.4064C7.1824 15.1824 7.1824 14.8184 7.4064 14.5934L10.1824 11.8174C10.4844 11.5154 11.0004 11.7294 11.0004 12.1554L11.001 14H14V11L12.1556 11.0004C11.758 11.0004 11.5451 10.5509 11.764 10.2454L11.8176 10.1824L14.5936 7.4064C14.8176 7.1824 15.1816 7.1824 15.4066 7.4064L18.1826 10.1824C18.4846 10.4844 18.2706 11.0004 17.8446 11.0004L16 11V14H19V12.1556C19 11.758 19.4495 11.5451 19.7542 11.764L19.817 11.8176L22.594 14.5936C22.818 14.8176 22.818 15.1816 22.594 15.4066L19.817 18.1826C19.516 18.4846 19 18.2706 19 17.8446V16H16V18.999L17.8444 18.9996C18.242 18.9996 18.4549 19.4491 18.236 19.7546L18.1824 19.8176L15.4064 22.5936C15.1824 22.8176 14.8184 22.8176 14.5934 22.5936L11.8174 19.8176C11.5154 19.5156 11.7294 18.9996 12.1554 18.9996L14 18.999V16H11.001L11.0004 17.8444Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_MOVE_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14.0764 6.5093C14.5864 5.9993 15.4134 5.9993 15.9234 6.5093L23.4904 14.0763C24.0004 14.5863 24.0004 15.4133 23.4904 15.9233L15.9234 23.4903C15.4134 24.0003 14.5864 24.0003 14.0764 23.4903L6.50939 15.9233C5.99939 15.4133 5.99939 14.5863 6.50939 14.0763L14.0764 6.5093Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M11.0004 17.8444C11.0004 18.2704 10.4844 18.4844 10.1824 18.1824L7.4064 15.4064C7.1824 15.1824 7.1824 14.8184 7.4064 14.5934L10.1824 11.8174C10.4844 11.5154 11.0004 11.7294 11.0004 12.1554L11.001 14H14V11L12.1556 11.0004C11.758 11.0004 11.5451 10.5509 11.764 10.2454L11.8176 10.1824L14.5936 7.4064C14.8176 7.1824 15.1816 7.1824 15.4066 7.4064L18.1826 10.1824C18.4846 10.4844 18.2706 11.0004 17.8446 11.0004L16 11V14H19V12.1556C19 11.758 19.4495 11.5451 19.7542 11.764L19.817 11.8176L22.594 14.5936C22.818 14.8176 22.818 15.1816 22.594 15.4066L19.817 18.1826C19.516 18.4846 19 18.2706 19 17.8446V16H16V18.999L17.8444 18.9996C18.242 18.9996 18.4549 19.4491 18.236 19.7546L18.1824 19.8176L15.4064 22.5936C15.1824 22.8176 14.8184 22.8176 14.5934 22.5936L11.8174 19.8176C11.5154 19.5156 11.7294 18.9996 12.1554 18.9996L14 18.999V16H11.001L11.0004 17.8444Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_LEFT: Icon = Icon {
    name: "ptr-resize-left",
    view: 28.0,
    body: r##"<path d="M14.0004 21C12.8974 21 12.0004 20.103 12.0004 19V9C12.0004 7.897 12.8974 7 14.0004 7C15.1034 7 16.0004 7.897 16.0004 9V19C16.0004 20.103 15.1034 21 14.0004 21ZM8.644 17.7852C8.432 17.7852 8.218 17.7342 8.027 17.6392L3.265 15.2562C2.794 15.0212 2.501 14.5482 2.5 14.0212C2.5 13.4932 2.793 13.0192 3.264 12.7842L8.026 10.4012C8.217 10.3052 8.431 10.2542 8.644 10.2542C9.407 10.2542 10.027 10.8752 10.027 11.6382V16.4022C10.027 16.7812 9.877 17.1352 9.604 17.3972C9.345 17.6472 9.003 17.7852 8.644 17.7852Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.0004 20C13.4484 20 13.0004 19.552 13.0004 19V9C13.0004 8.448 13.4484 8 14.0004 8C14.5524 8 15.0004 8.448 15.0004 9V19C15.0004 19.552 14.5524 20 14.0004 20ZM3.71199 14.362L8.47299 16.744C8.72699 16.871 9.02699 16.686 9.02699 16.402V11.638C9.02699 11.353 8.72699 11.168 8.47299 11.295L3.71199 13.678C3.42999 13.819 3.42999 14.221 3.71199 14.362Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_LEFT_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14.0004 21C12.8974 21 12.0004 20.103 12.0004 19V9C12.0004 7.897 12.8974 7 14.0004 7C15.1034 7 16.0004 7.897 16.0004 9V19C16.0004 20.103 15.1034 21 14.0004 21ZM8.644 17.7852C8.432 17.7852 8.218 17.7342 8.027 17.6392L3.265 15.2562C2.794 15.0212 2.501 14.5482 2.5 14.0212C2.5 13.4932 2.793 13.0192 3.264 12.7842L8.026 10.4012C8.217 10.3052 8.431 10.2542 8.644 10.2542C9.407 10.2542 10.027 10.8752 10.027 11.6382V16.4022C10.027 16.7812 9.877 17.1352 9.604 17.3972C9.345 17.6472 9.003 17.7852 8.644 17.7852Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.0004 20C13.4484 20 13.0004 19.552 13.0004 19V9C13.0004 8.448 13.4484 8 14.0004 8C14.5524 8 15.0004 8.448 15.0004 9V19C15.0004 19.552 14.5524 20 14.0004 20ZM3.71199 14.362L8.47299 16.744C8.72699 16.871 9.02699 16.686 9.02699 16.402V11.638C9.02699 11.353 8.72699 11.168 8.47299 11.295L3.71199 13.678C3.42999 13.819 3.42999 14.221 3.71199 14.362Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_RIGHT: Icon = Icon {
    name: "ptr-resize-right",
    view: 28.0,
    body: r##"<path d="M14 7C15.103 7 16 7.897 16 9V19C16 20.103 15.103 21 14 21C12.897 21 12 20.103 12 19V9C12 7.897 12.897 7 14 7ZM19.3564 10.2148C19.5684 10.2148 19.7824 10.2658 19.9734 10.3608L24.7354 12.7438C25.2064 12.9788 25.4994 13.4518 25.5004 13.9788C25.5004 14.5068 25.2074 14.9808 24.7364 15.2158L19.9744 17.5988C19.7834 17.6948 19.5694 17.7458 19.3564 17.7458C18.5934 17.7458 17.9734 17.1248 17.9734 16.3618V11.5978C17.9734 11.2188 18.1234 10.8648 18.3964 10.6028C18.6554 10.3528 18.9974 10.2148 19.3564 10.2148Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14 8C14.552 8 15 8.448 15 9V19C15 19.552 14.552 20 14 20C13.448 20 13 19.552 13 19V9C13 8.448 13.448 8 14 8ZM24.2884 13.638L19.5274 11.256C19.2734 11.129 18.9734 11.314 18.9734 11.598V16.362C18.9734 16.647 19.2734 16.832 19.5274 16.705L24.2884 14.322C24.5704 14.181 24.5704 13.779 24.2884 13.638Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_RIGHT_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14 7C15.103 7 16 7.897 16 9V19C16 20.103 15.103 21 14 21C12.897 21 12 20.103 12 19V9C12 7.897 12.897 7 14 7ZM19.3564 10.2148C19.5684 10.2148 19.7824 10.2658 19.9734 10.3608L24.7354 12.7438C25.2064 12.9788 25.4994 13.4518 25.5004 13.9788C25.5004 14.5068 25.2074 14.9808 24.7364 15.2158L19.9744 17.5988C19.7834 17.6948 19.5694 17.7458 19.3564 17.7458C18.5934 17.7458 17.9734 17.1248 17.9734 16.3618V11.5978C17.9734 11.2188 18.1234 10.8648 18.3964 10.6028C18.6554 10.3528 18.9974 10.2148 19.3564 10.2148Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14 8C14.552 8 15 8.448 15 9V19C15 19.552 14.552 20 14 20C13.448 20 13 19.552 13 19V9C13 8.448 13.448 8 14 8ZM24.2884 13.638L19.5274 11.256C19.2734 11.129 18.9734 11.314 18.9734 11.598V16.362C18.9734 16.647 19.2734 16.832 19.5274 16.705L24.2884 14.322C24.5704 14.181 24.5704 13.779 24.2884 13.638Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_UP: Icon = Icon {
    name: "ptr-resize-up",
    view: 28.0,
    body: r##"<path d="M7 14.0004C7 12.8974 7.897 12.0004 9 12.0004H19C20.103 12.0004 21 12.8974 21 14.0004C21 15.1034 20.103 16.0004 19 16.0004H9C7.897 16.0004 7 15.1034 7 14.0004ZM10.2148 8.644C10.2148 8.432 10.2658 8.218 10.3608 8.027L12.7438 3.265C12.9788 2.794 13.4518 2.501 13.9788 2.5C14.5068 2.5 14.9808 2.793 15.2158 3.264L17.5988 8.026C17.6948 8.217 17.7458 8.431 17.7458 8.644C17.7458 9.407 17.1248 10.027 16.3618 10.027H11.5978C11.2188 10.027 10.8648 9.877 10.6028 9.604C10.3528 9.345 10.2148 9.003 10.2148 8.644Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M8 14.0004C8 13.4484 8.448 13.0004 9 13.0004H19C19.552 13.0004 20 13.4484 20 14.0004C20 14.5524 19.552 15.0004 19 15.0004H9C8.448 15.0004 8 14.5524 8 14.0004ZM13.638 3.71199L11.256 8.47299C11.129 8.72699 11.314 9.02699 11.598 9.02699H16.362C16.647 9.02699 16.832 8.72699 16.705 8.47299L14.322 3.71199C14.181 3.42999 13.779 3.42999 13.638 3.71199Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_UP_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M7 14.0004C7 12.8974 7.897 12.0004 9 12.0004H19C20.103 12.0004 21 12.8974 21 14.0004C21 15.1034 20.103 16.0004 19 16.0004H9C7.897 16.0004 7 15.1034 7 14.0004ZM10.2148 8.644C10.2148 8.432 10.2658 8.218 10.3608 8.027L12.7438 3.265C12.9788 2.794 13.4518 2.501 13.9788 2.5C14.5068 2.5 14.9808 2.793 15.2158 3.264L17.5988 8.026C17.6948 8.217 17.7458 8.431 17.7458 8.644C17.7458 9.407 17.1248 10.027 16.3618 10.027H11.5978C11.2188 10.027 10.8648 9.877 10.6028 9.604C10.3528 9.345 10.2148 9.003 10.2148 8.644Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M8 14.0004C8 13.4484 8.448 13.0004 9 13.0004H19C19.552 13.0004 20 13.4484 20 14.0004C20 14.5524 19.552 15.0004 19 15.0004H9C8.448 15.0004 8 14.5524 8 14.0004ZM13.638 3.71199L11.256 8.47299C11.129 8.72699 11.314 9.02699 11.598 9.02699H16.362C16.647 9.02699 16.832 8.72699 16.705 8.47299L14.322 3.71199C14.181 3.42999 13.779 3.42999 13.638 3.71199Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_DOWN: Icon = Icon {
    name: "ptr-resize-down",
    view: 28.0,
    body: r##"<path d="M21 14C21 15.103 20.103 16 19 16H9C7.897 16 7 15.103 7 14C7 12.897 7.897 12 9 12H19C20.103 12 21 12.897 21 14ZM17.7852 19.3564C17.7852 19.5684 17.7342 19.7824 17.6392 19.9734L15.2562 24.7354C15.0212 25.2064 14.5482 25.4994 14.0212 25.5004C13.4932 25.5004 13.0192 25.2074 12.7842 24.7364L10.4012 19.9744C10.3052 19.7834 10.2542 19.5694 10.2542 19.3564C10.2542 18.5934 10.8752 17.9734 11.6382 17.9734H16.4022C16.7812 17.9734 17.1352 18.1234 17.3972 18.3964C17.6472 18.6554 17.7852 18.9974 17.7852 19.3564Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20 14C20 14.552 19.552 15 19 15H9C8.448 15 8 14.552 8 14C8 13.448 8.448 13 9 13H19C19.552 13 20 13.448 20 14ZM14.362 24.2884L16.744 19.5274C16.871 19.2734 16.686 18.9734 16.402 18.9734H11.638C11.353 18.9734 11.168 19.2734 11.295 19.5274L13.678 24.2884C13.819 24.5704 14.221 24.5704 14.362 24.2884Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_DOWN_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M21 14C21 15.103 20.103 16 19 16H9C7.897 16 7 15.103 7 14C7 12.897 7.897 12 9 12H19C20.103 12 21 12.897 21 14ZM17.7852 19.3564C17.7852 19.5684 17.7342 19.7824 17.6392 19.9734L15.2562 24.7354C15.0212 25.2064 14.5482 25.4994 14.0212 25.5004C13.4932 25.5004 13.0192 25.2074 12.7842 24.7364L10.4012 19.9744C10.3052 19.7834 10.2542 19.5694 10.2542 19.3564C10.2542 18.5934 10.8752 17.9734 11.6382 17.9734H16.4022C16.7812 17.9734 17.1352 18.1234 17.3972 18.3964C17.6472 18.6554 17.7852 18.9974 17.7852 19.3564Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20 14C20 14.552 19.552 15 19 15H9C8.448 15 8 14.552 8 14C8 13.448 8.448 13 9 13H19C19.552 13 20 13.448 20 14ZM14.362 24.2884L16.744 19.5274C16.871 19.2734 16.686 18.9734 16.402 18.9734H11.638C11.353 18.9734 11.168 19.2734 11.295 19.5274L13.678 24.2884C13.819 24.5704 14.221 24.5704 14.362 24.2884Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_LR: Icon = Icon {
    name: "ptr-resize-left-right",
    view: 28.0,
    body: r##"<path d="M14 21C12.8996 21 12.0047 20.103 12.0047 19V9C12.0047 7.897 12.8996 7 14 7C15.1005 7 15.9954 7.897 15.9954 9V19C15.9954 20.103 15.1005 21 14 21ZM19.3703 17.7852C18.6091 17.7852 17.9905 17.1652 17.9905 16.4022V11.6382C17.9905 10.8752 18.6091 10.2542 19.3703 10.2542C19.5828 10.2542 19.7973 10.3052 19.9879 10.4022L24.7368 12.7842C25.2077 13.0192 25.5 13.4932 25.5 14.0212C25.499 14.5482 25.2067 15.0212 24.7358 15.2572L19.9869 17.6392C19.7963 17.7342 19.5828 17.7852 19.3703 17.7852ZM8.62973 17.7852C8.41822 17.7852 8.20472 17.7342 8.01416 17.6392L3.26324 15.2562C2.79333 15.0212 2.50101 14.5482 2.50002 14.0212C2.50002 13.4932 2.79233 13.0192 3.26224 12.7842L8.01317 10.4012C8.20372 10.3052 8.41723 10.2542 8.62973 10.2542C9.39096 10.2542 10.0095 10.8752 10.0095 11.6382V16.4022C10.0095 16.7812 9.85986 17.1352 9.5875 17.3972C9.3291 17.6472 8.9879 17.7852 8.62973 17.7852Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14 20C13.4493 20 13.0023 19.552 13.0023 19V9C13.0023 8.448 13.4493 8 14 8C14.5507 8 14.9977 8.448 14.9977 9V19C14.9977 19.552 14.5507 20 14 20ZM24.2908 13.6775L19.5409 11.2955C19.2875 11.1685 18.9882 11.3535 18.9882 11.6375V16.4015C18.9882 16.6865 19.2875 16.8715 19.5409 16.7445L24.2908 14.3615C24.5722 14.2205 24.5722 13.8185 24.2908 13.6775ZM3.70919 14.362L8.45912 16.744C8.71253 16.871 9.01184 16.686 9.01184 16.402V11.638C9.01184 11.353 8.71253 11.168 8.45912 11.295L3.70919 13.678C3.42785 13.819 3.42785 14.221 3.70919 14.362Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_LR_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M14 21C12.8996 21 12.0047 20.103 12.0047 19V9C12.0047 7.897 12.8996 7 14 7C15.1005 7 15.9954 7.897 15.9954 9V19C15.9954 20.103 15.1005 21 14 21ZM19.3703 17.7852C18.6091 17.7852 17.9905 17.1652 17.9905 16.4022V11.6382C17.9905 10.8752 18.6091 10.2542 19.3703 10.2542C19.5828 10.2542 19.7973 10.3052 19.9879 10.4022L24.7368 12.7842C25.2077 13.0192 25.5 13.4932 25.5 14.0212C25.499 14.5482 25.2067 15.0212 24.7358 15.2572L19.9869 17.6392C19.7963 17.7342 19.5828 17.7852 19.3703 17.7852ZM8.62973 17.7852C8.41822 17.7852 8.20472 17.7342 8.01416 17.6392L3.26324 15.2562C2.79333 15.0212 2.50101 14.5482 2.50002 14.0212C2.50002 13.4932 2.79233 13.0192 3.26224 12.7842L8.01317 10.4012C8.20372 10.3052 8.41723 10.2542 8.62973 10.2542C9.39096 10.2542 10.0095 10.8752 10.0095 11.6382V16.4022C10.0095 16.7812 9.85986 17.1352 9.5875 17.3972C9.3291 17.6472 8.9879 17.7852 8.62973 17.7852Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14 20C13.4493 20 13.0023 19.552 13.0023 19V9C13.0023 8.448 13.4493 8 14 8C14.5507 8 14.9977 8.448 14.9977 9V19C14.9977 19.552 14.5507 20 14 20ZM24.2908 13.6775L19.5409 11.2955C19.2875 11.1685 18.9882 11.3535 18.9882 11.6375V16.4015C18.9882 16.6865 19.2875 16.8715 19.5409 16.7445L24.2908 14.3615C24.5722 14.2205 24.5722 13.8185 24.2908 13.6775ZM3.70919 14.362L8.45912 16.744C8.71253 16.871 9.01184 16.686 9.01184 16.402V11.638C9.01184 11.353 8.71253 11.168 8.45912 11.295L3.70919 13.678C3.42785 13.819 3.42785 14.221 3.70919 14.362Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_UD: Icon = Icon {
    name: "ptr-resize-up-down",
    view: 28.0,
    body: r##"<path d="M21 14C21 15.1004 20.103 15.9953 19 15.9953H9C7.897 15.9953 7 15.1004 7 14C7 12.8996 7.897 12.0047 9 12.0047H19C20.103 12.0047 21 12.8996 21 14ZM17.7852 8.62971C17.7852 9.39094 17.1652 10.0095 16.4022 10.0095H11.6382C10.8752 10.0095 10.2542 9.39094 10.2542 8.62971C10.2542 8.41721 10.3052 8.20271 10.4022 8.01215L12.7842 3.26322C13.0192 2.79232 13.4932 2.5 14.0212 2.5C14.5482 2.501 15.0212 2.79332 15.2572 3.26422L17.6392 8.01315C17.7342 8.20371 17.7852 8.41721 17.7852 8.62971ZM17.7852 19.3703C17.7852 19.5818 17.7342 19.7953 17.6392 19.9859L15.2562 24.7368C15.0212 25.2067 14.5482 25.499 14.0212 25.5C13.4932 25.5 13.0192 25.2077 12.7842 24.7378L10.4012 19.9868C10.3052 19.7963 10.2542 19.5828 10.2542 19.3703C10.2542 18.6091 10.8752 17.9905 11.6382 17.9905H16.4022C16.7812 17.9905 17.1352 18.1402 17.3972 18.4125C17.6472 18.6709 17.7852 19.0121 17.7852 19.3703Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20 14C20 14.5507 19.552 14.9977 19 14.9977H9C8.448 14.9977 8 14.5507 8 14C8 13.4493 8.448 13.0023 9 13.0023H19C19.552 13.0023 20 13.4493 20 14ZM13.6775 3.70918L11.2955 8.45911C11.1685 8.71252 11.3535 9.01182 11.6375 9.01182H16.4015C16.6865 9.01182 16.8715 8.71252 16.7445 8.45911L14.3615 3.70918C14.2205 3.42783 13.8185 3.42783 13.6775 3.70918ZM14.362 24.2908L16.744 19.5409C16.871 19.2875 16.686 18.9882 16.402 18.9882H11.638C11.353 18.9882 11.168 19.2875 11.295 19.5409L13.678 24.2908C13.819 24.5722 14.221 24.5722 14.362 24.2908Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_UD_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M21 14C21 15.1004 20.103 15.9953 19 15.9953H9C7.897 15.9953 7 15.1004 7 14C7 12.8996 7.897 12.0047 9 12.0047H19C20.103 12.0047 21 12.8996 21 14ZM17.7852 8.62971C17.7852 9.39094 17.1652 10.0095 16.4022 10.0095H11.6382C10.8752 10.0095 10.2542 9.39094 10.2542 8.62971C10.2542 8.41721 10.3052 8.20271 10.4022 8.01215L12.7842 3.26322C13.0192 2.79232 13.4932 2.5 14.0212 2.5C14.5482 2.501 15.0212 2.79332 15.2572 3.26422L17.6392 8.01315C17.7342 8.20371 17.7852 8.41721 17.7852 8.62971ZM17.7852 19.3703C17.7852 19.5818 17.7342 19.7953 17.6392 19.9859L15.2562 24.7368C15.0212 25.2067 14.5482 25.499 14.0212 25.5C13.4932 25.5 13.0192 25.2077 12.7842 24.7378L10.4012 19.9868C10.3052 19.7963 10.2542 19.5828 10.2542 19.3703C10.2542 18.6091 10.8752 17.9905 11.6382 17.9905H16.4022C16.7812 17.9905 17.1352 18.1402 17.3972 18.4125C17.6472 18.6709 17.7852 19.0121 17.7852 19.3703Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20 14C20 14.5507 19.552 14.9977 19 14.9977H9C8.448 14.9977 8 14.5507 8 14C8 13.4493 8.448 13.0023 9 13.0023H19C19.552 13.0023 20 13.4493 20 14ZM13.6775 3.70918L11.2955 8.45911C11.1685 8.71252 11.3535 9.01182 11.6375 9.01182H16.4015C16.6865 9.01182 16.8715 8.71252 16.7445 8.45911L14.3615 3.70918C14.2205 3.42783 13.8185 3.42783 13.6775 3.70918ZM14.362 24.2908L16.744 19.5409C16.871 19.2875 16.686 18.9882 16.402 18.9882H11.638C11.353 18.9882 11.168 19.2875 11.295 19.5409L13.678 24.2908C13.819 24.5722 14.221 24.5722 14.362 24.2908Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_NS: Icon = Icon {
    name: "ptr-resize-ns",
    view: 28.0,
    body: r##"<path d="M18.204 17.4693C18.203 17.6943 18.15 17.9203 18.049 18.1223L15.294 23.6303C15.045 24.1283 14.544 24.4383 13.987 24.4383C13.43 24.4383 12.929 24.1283 12.68 23.6303L9.92502 18.1223C9.82402 17.9203 9.77002 17.6943 9.77002 17.4693C9.77002 16.6633 10.426 16.0083 11.232 16.0083H16.742C17.142 16.0083 17.517 16.1663 17.793 16.4543C18.058 16.7283 18.204 17.0893 18.204 17.4693ZM18.2031 10.546C18.2031 11.352 17.5481 12.008 16.7411 12.008H11.2321C10.4261 12.008 9.77012 11.353 9.77012 10.546C9.77012 10.321 9.82412 10.096 9.92512 9.89302L12.6801 4.38802C12.9291 3.89002 13.4301 3.58002 13.9871 3.58002C14.5441 3.58002 15.0451 3.89002 15.2941 4.38802L18.0491 9.89302C18.1501 10.095 18.2031 10.321 18.2031 10.546Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.3992 23.1833L17.1542 17.6753C17.3072 17.3683 17.0842 17.0083 16.7412 17.0083H11.2322C10.8892 17.0083 10.6662 17.3683 10.8192 17.6753L13.5742 23.1833C13.7442 23.5233 14.2292 23.5233 14.3992 23.1833ZM13.5743 4.83508L10.8193 10.3401C10.6663 10.6471 10.8893 11.0081 11.2323 11.0081H16.7413C17.0843 11.0081 17.3073 10.6471 17.1543 10.3401L14.3993 4.83508C14.2293 4.49508 13.7443 4.49508 13.5743 4.83508Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_NS_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M18.204 17.4693C18.203 17.6943 18.15 17.9203 18.049 18.1223L15.294 23.6303C15.045 24.1283 14.544 24.4383 13.987 24.4383C13.43 24.4383 12.929 24.1283 12.68 23.6303L9.92502 18.1223C9.82402 17.9203 9.77002 17.6943 9.77002 17.4693C9.77002 16.6633 10.426 16.0083 11.232 16.0083H16.742C17.142 16.0083 17.517 16.1663 17.793 16.4543C18.058 16.7283 18.204 17.0893 18.204 17.4693ZM18.2031 10.546C18.2031 11.352 17.5481 12.008 16.7411 12.008H11.2321C10.4261 12.008 9.77012 11.353 9.77012 10.546C9.77012 10.321 9.82412 10.096 9.92512 9.89302L12.6801 4.38802C12.9291 3.89002 13.4301 3.58002 13.9871 3.58002C14.5441 3.58002 15.0451 3.89002 15.2941 4.38802L18.0491 9.89302C18.1501 10.095 18.2031 10.321 18.2031 10.546Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M14.3992 23.1833L17.1542 17.6753C17.3072 17.3683 17.0842 17.0083 16.7412 17.0083H11.2322C10.8892 17.0083 10.6662 17.3683 10.8192 17.6753L13.5742 23.1833C13.7442 23.5233 14.2292 23.5233 14.3992 23.1833ZM13.5743 4.83508L10.8193 10.3401C10.6663 10.6471 10.8893 11.0081 11.2323 11.0081H16.7413C17.0843 11.0081 17.3073 10.6471 17.1543 10.3401L14.3993 4.83508C14.2293 4.49508 13.7443 4.49508 13.5743 4.83508Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_WE: Icon = Icon {
    name: "ptr-resize-we",
    view: 28.0,
    body: r##"<path d="M17.7634 10C17.9884 10.001 18.2144 10.054 18.4164 10.155L23.9244 12.91C24.4224 13.159 24.7324 13.66 24.7324 14.217C24.7324 14.774 24.4224 15.275 23.9244 15.524L18.4164 18.279C18.2144 18.38 17.9884 18.434 17.7634 18.434C16.9574 18.434 16.3024 17.778 16.3024 16.972V11.462C16.3024 11.062 16.4604 10.687 16.7484 10.411C17.0224 10.146 17.3834 10 17.7634 10ZM10.84 10.001C11.646 10.001 12.302 10.656 12.302 11.463V16.972C12.302 17.778 11.647 18.434 10.84 18.434C10.615 18.434 10.39 18.38 10.187 18.279L4.68202 15.524C4.18402 15.275 3.87402 14.774 3.87402 14.217C3.87402 13.66 4.18402 13.159 4.68202 12.91L10.187 10.155C10.389 10.054 10.615 10.001 10.84 10.001Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M23.4773 13.8049L17.9693 11.0499C17.6623 10.8969 17.3023 11.1199 17.3023 11.4629V16.9719C17.3023 17.3149 17.6623 17.5379 17.9693 17.3849L23.4773 14.6299C23.8173 14.4599 23.8173 13.9749 23.4773 13.8049ZM5.12921 14.6298L10.6342 17.3848C10.9412 17.5378 11.3022 17.3148 11.3022 16.9718V11.4628C11.3022 11.1198 10.9412 10.8968 10.6342 11.0498L5.12921 13.8048C4.78921 13.9748 4.78921 14.4598 5.12921 14.6298Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_WE_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M17.7634 10C17.9884 10.001 18.2144 10.054 18.4164 10.155L23.9244 12.91C24.4224 13.159 24.7324 13.66 24.7324 14.217C24.7324 14.774 24.4224 15.275 23.9244 15.524L18.4164 18.279C18.2144 18.38 17.9884 18.434 17.7634 18.434C16.9574 18.434 16.3024 17.778 16.3024 16.972V11.462C16.3024 11.062 16.4604 10.687 16.7484 10.411C17.0224 10.146 17.3834 10 17.7634 10ZM10.84 10.001C11.646 10.001 12.302 10.656 12.302 11.463V16.972C12.302 17.778 11.647 18.434 10.84 18.434C10.615 18.434 10.39 18.38 10.187 18.279L4.68202 15.524C4.18402 15.275 3.87402 14.774 3.87402 14.217C3.87402 13.66 4.18402 13.159 4.68202 12.91L10.187 10.155C10.389 10.054 10.615 10.001 10.84 10.001Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M23.4773 13.8049L17.9693 11.0499C17.6623 10.8969 17.3023 11.1199 17.3023 11.4629V16.9719C17.3023 17.3149 17.6623 17.5379 17.9693 17.3849L23.4773 14.6299C23.8173 14.4599 23.8173 13.9749 23.4773 13.8049ZM5.12921 14.6298L10.6342 17.3848C10.9412 17.5378 11.3022 17.3148 11.3022 16.9718V11.4628C11.3022 11.1198 10.9412 10.8968 10.6342 11.0498L5.12921 13.8048C4.78921 13.9748 4.78921 14.4598 5.12921 14.6298Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_NESW: Icon = Icon {
    name: "ptr-resize-nesw",
    view: 28.0,
    body: r##"<path d="M10.64 13.4659L14.5353 17.3601C14.8182 17.643 14.9701 18.0188 14.9621 18.4176C14.9551 18.7994 14.8042 19.1573 14.5353 19.4262C14.3754 19.5841 14.1785 19.707 13.9636 19.778L8.1241 21.7241C7.59533 21.9 7.02258 21.7651 6.62875 21.3713C6.23492 20.9775 6.09998 20.4037 6.2759 19.876L8.22206 14.0366C8.29303 13.8217 8.41498 13.6238 8.57391 13.4649C9.14366 12.8961 10.0703 12.8961 10.64 13.4659ZM21.3713 6.62874C21.7651 7.02256 21.9 7.59531 21.7241 8.12307L19.781 13.9614C19.71 14.1763 19.587 14.3732 19.4281 14.5322C18.8584 15.1019 17.9318 15.1019 17.362 14.5322L13.4677 10.6379C12.8979 10.0692 12.8979 9.14261 13.4677 8.57186C13.6266 8.41294 13.8245 8.29199 14.0394 8.22002L19.8769 6.2759C20.4047 6.09998 20.9774 6.23492 21.3713 6.62874Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M7.80821 20.7821L13.6512 18.8351C13.9762 18.7271 14.0732 18.3141 13.8312 18.0721L9.93521 14.1761C9.69321 13.9331 9.28021 14.0311 9.17121 14.3561L7.22521 20.1991C7.10521 20.5591 7.44821 20.9021 7.80821 20.7821ZM20.199 7.22463L14.358 9.16963C14.033 9.27763 13.936 9.69063 14.178 9.93363L18.074 13.8286C18.316 14.0716 18.729 13.9736 18.837 13.6486L20.782 7.80763C20.902 7.44763 20.559 7.10463 20.199 7.22463Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_NESW_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M10.64 13.4659L14.5353 17.3601C14.8182 17.643 14.9701 18.0188 14.9621 18.4176C14.9551 18.7994 14.8042 19.1573 14.5353 19.4262C14.3754 19.5841 14.1785 19.707 13.9636 19.778L8.1241 21.7241C7.59533 21.9 7.02258 21.7651 6.62875 21.3713C6.23492 20.9775 6.09998 20.4037 6.2759 19.876L8.22206 14.0366C8.29303 13.8217 8.41498 13.6238 8.57391 13.4649C9.14366 12.8961 10.0703 12.8961 10.64 13.4659ZM21.3713 6.62874C21.7651 7.02256 21.9 7.59531 21.7241 8.12307L19.781 13.9614C19.71 14.1763 19.587 14.3732 19.4281 14.5322C18.8584 15.1019 17.9318 15.1019 17.362 14.5322L13.4677 10.6379C12.8979 10.0692 12.8979 9.14261 13.4677 8.57186C13.6266 8.41294 13.8245 8.29199 14.0394 8.22002L19.8769 6.2759C20.4047 6.09998 20.9774 6.23492 21.3713 6.62874Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M7.80821 20.7821L13.6512 18.8351C13.9762 18.7271 14.0732 18.3141 13.8312 18.0721L9.93521 14.1761C9.69321 13.9331 9.28021 14.0311 9.17121 14.3561L7.22521 20.1991C7.10521 20.5591 7.44821 20.9021 7.80821 20.7821ZM20.199 7.22463L14.358 9.16963C14.033 9.27763 13.936 9.69063 14.178 9.93363L18.074 13.8286C18.316 14.0716 18.729 13.9736 18.837 13.6486L20.782 7.80763C20.902 7.44763 20.559 7.10463 20.199 7.22463Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_RESIZE_NWSE: Icon = Icon {
    name: "ptr-resize-nwse",
    view: 28.0,
    body: r##"<path d="M17.36 13.4659C17.9298 12.8961 18.8564 12.8961 19.4261 13.4649C19.585 13.6238 19.707 13.8217 19.778 14.0366L21.7241 19.876C21.9 20.4037 21.7651 20.9775 21.3713 21.3713C20.9774 21.7651 20.4047 21.9 19.8759 21.7241L14.0364 19.778C13.8215 19.707 13.6246 19.5841 13.4647 19.4262C13.1958 19.1573 13.0449 18.7994 13.0379 18.4176C13.0299 18.0188 13.1818 17.643 13.4647 17.3601L17.36 13.4659ZM6.62875 6.62874C7.02258 6.23492 7.59533 6.09998 8.1231 6.2759L13.9606 8.22002C14.1755 8.29199 14.3734 8.41294 14.5323 8.57186C15.1021 9.14261 15.1021 10.0692 14.5323 10.6379L10.638 14.5322C10.0683 15.1019 9.14166 15.1019 8.57191 14.5322C8.41298 14.3732 8.29003 14.1763 8.21906 13.9614L6.2759 8.12307C6.09998 7.59531 6.23492 7.02256 6.62875 6.62874Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20.1926 20.7755L14.3521 18.8294C14.0272 18.7215 13.9303 18.3087 14.1722 18.0668L18.0665 14.1725C18.3084 13.9296 18.7212 14.0276 18.8302 14.3524L20.7753 20.1928C20.8953 20.5526 20.5524 20.8955 20.1926 20.7755ZM7.80703 7.22416L13.6455 9.16828C13.9704 9.27623 14.0683 9.68904 13.8254 9.93194L9.93111 13.8252C9.68921 14.0681 9.27639 13.9701 9.16844 13.6453L7.22428 7.80689C7.10433 7.44706 7.44718 7.10421 7.80703 7.22416Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_RESIZE_NWSE_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M17.36 13.4659C17.9298 12.8961 18.8564 12.8961 19.4261 13.4649C19.585 13.6238 19.707 13.8217 19.778 14.0366L21.7241 19.876C21.9 20.4037 21.7651 20.9775 21.3713 21.3713C20.9774 21.7651 20.4047 21.9 19.8759 21.7241L14.0364 19.778C13.8215 19.707 13.6246 19.5841 13.4647 19.4262C13.1958 19.1573 13.0449 18.7994 13.0379 18.4176C13.0299 18.0188 13.1818 17.643 13.4647 17.3601L17.36 13.4659ZM6.62875 6.62874C7.02258 6.23492 7.59533 6.09998 8.1231 6.2759L13.9606 8.22002C14.1755 8.29199 14.3734 8.41294 14.5323 8.57186C15.1021 9.14261 15.1021 10.0692 14.5323 10.6379L10.638 14.5322C10.0683 15.1019 9.14166 15.1019 8.57191 14.5322C8.41298 14.3732 8.29003 14.1763 8.21906 13.9614L6.2759 8.12307C6.09998 7.59531 6.23492 7.02256 6.62875 6.62874Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M20.1926 20.7755L14.3521 18.8294C14.0272 18.7215 13.9303 18.3087 14.1722 18.0668L18.0665 14.1725C18.3084 13.9296 18.7212 14.0276 18.8302 14.3524L20.7753 20.1928C20.8953 20.5526 20.5524 20.8955 20.1926 20.7755ZM7.80703 7.22416L13.6455 9.16828C13.9704 9.27623 14.0683 9.68904 13.8254 9.93194L9.93111 13.8252C9.68921 14.0681 9.27639 13.9701 9.16844 13.6453L7.22428 7.80689C7.10433 7.44706 7.44718 7.10421 7.80703 7.22416Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_ZOOM_IN: Icon = Icon {
    name: "ptr-zoom-in",
    view: 28.0,
    body: r##"<path d="M22 15C22 18.866 18.866 22 15 22C11.134 22 8 18.866 8 15C8 11.134 11.134 8 15 8C18.866 8 22 11.134 22 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M20.2532 15C20.2532 17.901 17.9012 20.253 15.0002 20.253C12.0982 20.253 9.74719 17.901 9.74719 15C9.74719 12.099 12.0982 9.74701 15.0002 9.74701C17.9012 9.74701 20.2532 12.099 20.2532 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M15 18.5C14.448 18.5 14 18.052 14 17.5V12.5C14 11.948 14.448 11.5 15 11.5C15.552 11.5 16 11.948 16 12.5V17.5C16 18.052 15.552 18.5 15 18.5Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M11.5 15C11.5 14.448 11.948 14 12.5 14H17.5C18.052 14 18.5 14.448 18.5 15C18.5 15.552 18.052 16 17.5 16H12.5C11.948 16 11.5 15.552 11.5 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M24.9315 24.9316C25.3215 24.5416 25.3215 23.9076 24.9315 23.5176L20.1895 18.7756L18.7755 20.1896L23.5175 24.9316C23.9075 25.3216 24.5415 25.3216 24.9315 24.9316Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_ZOOM_IN_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M22 15C22 18.866 18.866 22 15 22C11.134 22 8 18.866 8 15C8 11.134 11.134 8 15 8C18.866 8 22 11.134 22 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M20.2532 15C20.2532 17.901 17.9012 20.253 15.0002 20.253C12.0982 20.253 9.74719 17.901 9.74719 15C9.74719 12.099 12.0982 9.74701 15.0002 9.74701C17.9012 9.74701 20.2532 12.099 20.2532 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M15 18.5C14.448 18.5 14 18.052 14 17.5V12.5C14 11.948 14.448 11.5 15 11.5C15.552 11.5 16 11.948 16 12.5V17.5C16 18.052 15.552 18.5 15 18.5Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M11.5 15C11.5 14.448 11.948 14 12.5 14H17.5C18.052 14 18.5 14.448 18.5 15C18.5 15.552 18.052 16 17.5 16H12.5C11.948 16 11.5 15.552 11.5 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M24.9315 24.9316C25.3215 24.5416 25.3215 23.9076 24.9315 23.5176L20.1895 18.7756L18.7755 20.1896L23.5175 24.9316C23.9075 25.3216 24.5415 25.3216 24.9315 24.9316Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_ZOOM_OUT: Icon = Icon {
    name: "ptr-zoom-out",
    view: 28.0,
    body: r##"<path d="M22 15C22 18.866 18.866 22 15 22C11.134 22 8 18.866 8 15C8 11.134 11.134 8 15 8C18.866 8 22 11.134 22 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M20.2532 15C20.2532 17.901 17.9012 20.253 15.0002 20.253C12.0982 20.253 9.74719 17.901 9.74719 15C9.74719 12.099 12.0982 9.74701 15.0002 9.74701C17.9012 9.74701 20.2532 12.099 20.2532 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M11.5 15C11.5 14.448 11.948 14 12.5 14H17.5C18.052 14 18.5 14.448 18.5 15C18.5 15.552 18.052 16 17.5 16H12.5C11.948 16 11.5 15.552 11.5 15ZM24.9315 24.9316C25.3215 24.5416 25.3215 23.9076 24.9315 23.5176L20.1895 18.7756L18.7755 20.1896L23.5175 24.9316C23.9075 25.3216 24.5415 25.3216 24.9315 24.9316Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/>"##,
};

static PTR_ZOOM_OUT_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M22 15C22 18.866 18.866 22 15 22C11.134 22 8 18.866 8 15C8 11.134 11.134 8 15 8C18.866 8 22 11.134 22 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/><path d="M20.2532 15C20.2532 17.901 17.9012 20.253 15.0002 20.253C12.0982 20.253 9.74719 17.901 9.74719 15C9.74719 12.099 12.0982 9.74701 15.0002 9.74701C17.9012 9.74701 20.2532 12.099 20.2532 15Z" fill-rule="evenodd" clip-rule="evenodd" fill="#FFFFFF"/><path d="M11.5 15C11.5 14.448 11.948 14 12.5 14H17.5C18.052 14 18.5 14.448 18.5 15C18.5 15.552 18.052 16 17.5 16H12.5C11.948 16 11.5 15.552 11.5 15ZM24.9315 24.9316C25.3215 24.5416 25.3215 23.9076 24.9315 23.5176L20.1895 18.7756L18.7755 20.1896L23.5175 24.9316C23.9075 25.3216 24.5415 25.3216 24.9315 24.9316Z" fill-rule="evenodd" clip-rule="evenodd" fill="#000000"/></svg>"##;

static PTR_BEACHBALL: Icon = Icon {
    name: "ptr-beachball",
    view: 28.0,
    body: r##"<g filter="url(#filter0_d_2302_7074)"><path d="M10.0456 5.54446C10.819 5.64043 11.5864 5.88964 12.3039 6.30385C15.1736 7.9607 16.1569 11.6302 14.5 14.5C12.8432 11.6302 9.17363 10.647 6.30387 12.3039C5.58748 12.7175 4.98865 13.2565 4.5191 13.8772C4.74379 10.2206 6.93358 7.09534 10.0456 5.54446Z" fill="url(#paint0_linear_2302_7074)"/><path d="M4.51911 13.8772C4.98865 13.2565 5.58748 12.7175 6.30388 12.3038C9.17363 10.647 12.8432 11.6302 14.5 14.5C11.1863 14.5 8.50003 17.1863 8.50003 20.5C8.50003 21.3277 8.66763 22.1163 8.97074 22.8336C6.27604 21.0421 4.50003 17.9784 4.50003 14.5C4.50003 14.2908 4.50645 14.0832 4.51911 13.8772Z" fill="url(#paint1_linear_2302_7074)"/><path d="M8.97074 22.8336C8.66763 22.1163 8.50003 21.3277 8.50003 20.5C8.50003 17.1863 11.1863 14.5 14.5 14.5C12.8432 17.3698 13.8264 21.0393 16.6962 22.6962C17.4136 23.1104 18.181 23.3596 18.9545 23.4555C17.6132 24.124 16.1005 24.5 14.5 24.5C12.4556 24.5 10.5545 23.8865 8.97074 22.8336Z" fill="url(#paint2_linear_2302_7074)"/><path d="M18.9545 23.4555C18.181 23.3596 17.4136 23.1104 16.6962 22.6962C13.8264 21.0393 12.8432 17.3698 14.5 14.5C16.1569 17.3698 19.8264 18.353 22.6962 16.6962C23.4126 16.2825 24.0114 15.7435 24.4809 15.1228C24.2563 18.7794 22.0665 21.9047 18.9545 23.4555Z" fill="url(#paint3_linear_2302_7074)"/><path d="M24.481 15.1228C24.0114 15.7435 23.4126 16.2825 22.6962 16.6962C19.8264 18.353 16.1569 17.3698 14.5 14.5C17.8137 14.5 20.5 11.8137 20.5 8.5C20.5 7.6723 20.3324 6.88374 20.0293 6.16642C22.724 7.95792 24.5 11.0216 24.5 14.5C24.5 14.7092 24.4936 14.9168 24.481 15.1228Z" fill="url(#paint4_linear_2302_7074)"/><path d="M20.0293 6.16642C20.3324 6.88375 20.5 7.6723 20.5 8.5C20.5 11.8137 17.8137 14.5 14.5 14.5C16.1569 11.6302 15.1736 7.9607 12.3039 6.30385C11.5864 5.88964 10.819 5.64043 10.0456 5.54445C11.3869 4.87599 12.8996 4.5 14.5 4.5C16.5444 4.5 18.4455 5.11349 20.0293 6.16642Z" fill="url(#paint5_linear_2302_7074)"/></g><defs><filter id="filter0_d_2302_7074" x="2.50003" y="3.5" width="24" height="24" filterUnits="userSpaceOnUse" color-interpolation-filters="sRGB"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feColorMatrix in="SourceAlpha" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 127 0" result="hardAlpha"/><feOffset dy="1"/><feGaussianBlur stdDeviation="1"/><feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.4049 0"/><feBlend mode="normal" in2="BackgroundImageFix" result="effect1_dropShadow_2302_7074"/><feBlend mode="normal" in="SourceGraphic" in2="effect1_dropShadow_2302_7074" result="shape"/></filter><linearGradient id="paint0_linear_2302_7074" x1="543.808" y1="5.54446" x2="543.808" y2="901.099" gradientUnits="userSpaceOnUse"><stop stop-color="#FFD305"/><stop offset="1" stop-color="#FDCF01"/></linearGradient><linearGradient id="paint1_linear_2302_7074" x1="504.5" y1="11.499" x2="504.5" y2="1144.96" gradientUnits="userSpaceOnUse"><stop stop-color="#52CF30"/><stop offset="1" stop-color="#3BBD1C"/></linearGradient><linearGradient id="paint2_linear_2302_7074" x1="531.223" y1="14.5" x2="531.223" y2="1014.5" gradientUnits="userSpaceOnUse"><stop stop-color="#14ADF6"/><stop offset="1" stop-color="#1191F4"/></linearGradient><linearGradient id="paint3_linear_2302_7074" x1="552.984" y1="14.5" x2="552.984" y2="910.055" gradientUnits="userSpaceOnUse"><stop stop-color="#CA70E1"/><stop offset="1" stop-color="#B452CB"/></linearGradient><linearGradient id="paint4_linear_2302_7074" x1="514.5" y1="6.16642" x2="514.5" y2="1139.62" gradientUnits="userSpaceOnUse"><stop stop-color="#FF645D"/><stop offset="1" stop-color="#FF4332"/></linearGradient><linearGradient id="paint5_linear_2302_7074" x1="532.769" y1="4.5" x2="532.769" y2="1004.5" gradientUnits="userSpaceOnUse"><stop stop-color="#FBB114"/><stop offset="1" stop-color="#FF9508"/></linearGradient></defs>"##,
};

static PTR_BEACHBALL_SVG: &str = r##"<svg width="28" height="28" viewBox="0 0 28 28" fill="none" xmlns="http://www.w3.org/2000/svg"><g filter="url(#filter0_d_2302_7074)"><path d="M10.0456 5.54446C10.819 5.64043 11.5864 5.88964 12.3039 6.30385C15.1736 7.9607 16.1569 11.6302 14.5 14.5C12.8432 11.6302 9.17363 10.647 6.30387 12.3039C5.58748 12.7175 4.98865 13.2565 4.5191 13.8772C4.74379 10.2206 6.93358 7.09534 10.0456 5.54446Z" fill="url(#paint0_linear_2302_7074)"/><path d="M4.51911 13.8772C4.98865 13.2565 5.58748 12.7175 6.30388 12.3038C9.17363 10.647 12.8432 11.6302 14.5 14.5C11.1863 14.5 8.50003 17.1863 8.50003 20.5C8.50003 21.3277 8.66763 22.1163 8.97074 22.8336C6.27604 21.0421 4.50003 17.9784 4.50003 14.5C4.50003 14.2908 4.50645 14.0832 4.51911 13.8772Z" fill="url(#paint1_linear_2302_7074)"/><path d="M8.97074 22.8336C8.66763 22.1163 8.50003 21.3277 8.50003 20.5C8.50003 17.1863 11.1863 14.5 14.5 14.5C12.8432 17.3698 13.8264 21.0393 16.6962 22.6962C17.4136 23.1104 18.181 23.3596 18.9545 23.4555C17.6132 24.124 16.1005 24.5 14.5 24.5C12.4556 24.5 10.5545 23.8865 8.97074 22.8336Z" fill="url(#paint2_linear_2302_7074)"/><path d="M18.9545 23.4555C18.181 23.3596 17.4136 23.1104 16.6962 22.6962C13.8264 21.0393 12.8432 17.3698 14.5 14.5C16.1569 17.3698 19.8264 18.353 22.6962 16.6962C23.4126 16.2825 24.0114 15.7435 24.4809 15.1228C24.2563 18.7794 22.0665 21.9047 18.9545 23.4555Z" fill="url(#paint3_linear_2302_7074)"/><path d="M24.481 15.1228C24.0114 15.7435 23.4126 16.2825 22.6962 16.6962C19.8264 18.353 16.1569 17.3698 14.5 14.5C17.8137 14.5 20.5 11.8137 20.5 8.5C20.5 7.6723 20.3324 6.88374 20.0293 6.16642C22.724 7.95792 24.5 11.0216 24.5 14.5C24.5 14.7092 24.4936 14.9168 24.481 15.1228Z" fill="url(#paint4_linear_2302_7074)"/><path d="M20.0293 6.16642C20.3324 6.88375 20.5 7.6723 20.5 8.5C20.5 11.8137 17.8137 14.5 14.5 14.5C16.1569 11.6302 15.1736 7.9607 12.3039 6.30385C11.5864 5.88964 10.819 5.64043 10.0456 5.54445C11.3869 4.87599 12.8996 4.5 14.5 4.5C16.5444 4.5 18.4455 5.11349 20.0293 6.16642Z" fill="url(#paint5_linear_2302_7074)"/></g><defs><filter id="filter0_d_2302_7074" x="2.50003" y="3.5" width="24" height="24" filterUnits="userSpaceOnUse" color-interpolation-filters="sRGB"><feFlood flood-opacity="0" result="BackgroundImageFix"/><feColorMatrix in="SourceAlpha" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 127 0" result="hardAlpha"/><feOffset dy="1"/><feGaussianBlur stdDeviation="1"/><feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.4049 0"/><feBlend mode="normal" in2="BackgroundImageFix" result="effect1_dropShadow_2302_7074"/><feBlend mode="normal" in="SourceGraphic" in2="effect1_dropShadow_2302_7074" result="shape"/></filter><linearGradient id="paint0_linear_2302_7074" x1="543.808" y1="5.54446" x2="543.808" y2="901.099" gradientUnits="userSpaceOnUse"><stop stop-color="#FFD305"/><stop offset="1" stop-color="#FDCF01"/></linearGradient><linearGradient id="paint1_linear_2302_7074" x1="504.5" y1="11.499" x2="504.5" y2="1144.96" gradientUnits="userSpaceOnUse"><stop stop-color="#52CF30"/><stop offset="1" stop-color="#3BBD1C"/></linearGradient><linearGradient id="paint2_linear_2302_7074" x1="531.223" y1="14.5" x2="531.223" y2="1014.5" gradientUnits="userSpaceOnUse"><stop stop-color="#14ADF6"/><stop offset="1" stop-color="#1191F4"/></linearGradient><linearGradient id="paint3_linear_2302_7074" x1="552.984" y1="14.5" x2="552.984" y2="910.055" gradientUnits="userSpaceOnUse"><stop stop-color="#CA70E1"/><stop offset="1" stop-color="#B452CB"/></linearGradient><linearGradient id="paint4_linear_2302_7074" x1="514.5" y1="6.16642" x2="514.5" y2="1139.62" gradientUnits="userSpaceOnUse"><stop stop-color="#FF645D"/><stop offset="1" stop-color="#FF4332"/></linearGradient><linearGradient id="paint5_linear_2302_7074" x1="532.769" y1="4.5" x2="532.769" y2="1004.5" gradientUnits="userSpaceOnUse"><stop stop-color="#FBB114"/><stop offset="1" stop-color="#FF9508"/></linearGradient></defs></svg>"##;

impl PointerKind {
    /// All 21 official macOS 27 `PointerKind` variants.
    pub const ALL: [PointerKind; 21] = [
        Self::Default,
        Self::DefaultWithMenuBadge,
        Self::HandPointing,
        Self::HandOpen,
        Self::HandGrabbing,
        Self::TextCursor,
        Self::Cross,
        Self::Move,
        Self::ResizeLeft,
        Self::ResizeRight,
        Self::ResizeUp,
        Self::ResizeDown,
        Self::ResizeLeftRight,
        Self::ResizeUpDown,
        Self::ResizeNorthSouth,
        Self::ResizeWestEast,
        Self::ResizeNorthEastSouthWest,
        Self::ResizeNorthWestSouthEast,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::Beachball,
    ];

    /// Official Figma pointer name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::DefaultWithMenuBadge => "Default with Menu Badge",
            Self::HandPointing => "Hand (Pointing)",
            Self::HandOpen => "Hand (Open)",
            Self::HandGrabbing => "Hand (Grabbing)",
            Self::TextCursor => "Text Cursor",
            Self::Cross => "Cross",
            Self::Move => "Move",
            Self::ResizeLeft => "Resize (Left)",
            Self::ResizeRight => "Resize (Right)",
            Self::ResizeUp => "Resize (Up)",
            Self::ResizeDown => "Resize (Down)",
            Self::ResizeLeftRight => "Resize (Left-Right)",
            Self::ResizeUpDown => "Resize (Up-Down)",
            Self::ResizeNorthSouth => "Resize North-South",
            Self::ResizeWestEast => "Resize West-East",
            Self::ResizeNorthEastSouthWest => "Resize North-East South-West",
            Self::ResizeNorthWestSouthEast => "Resize North-West South-East",
            Self::ZoomIn => "Zoom In",
            Self::ZoomOut => "Zoom Out",
            Self::Beachball => "Beachball",
        }
    }

    /// Official verbatim SVG `viewBox` dimensions `(width, height)` in points (`28×28` base grid,
    /// `Default` `28×29`, `DefaultWithMenuBadge` `30×41`, `HandPointing` `28×31`).
    #[inline]
    pub const fn native_size(self) -> (f32, f32) {
        match self {
            Self::Default => (28.0, 29.0),
            Self::DefaultWithMenuBadge => (30.0, 41.0),
            Self::HandPointing => (28.0, 31.0),
            Self::HandOpen => (28.0, 28.0),
            Self::HandGrabbing => (28.0, 28.0),
            Self::TextCursor => (28.0, 28.0),
            Self::Cross => (28.0, 28.0),
            Self::Move => (28.0, 28.0),
            Self::ResizeLeft => (28.0, 28.0),
            Self::ResizeRight => (28.0, 28.0),
            Self::ResizeUp => (28.0, 28.0),
            Self::ResizeDown => (28.0, 28.0),
            Self::ResizeLeftRight => (28.0, 28.0),
            Self::ResizeUpDown => (28.0, 28.0),
            Self::ResizeNorthSouth => (28.0, 28.0),
            Self::ResizeWestEast => (28.0, 28.0),
            Self::ResizeNorthEastSouthWest => (28.0, 28.0),
            Self::ResizeNorthWestSouthEast => (28.0, 28.0),
            Self::ZoomIn => (28.0, 28.0),
            Self::ZoomOut => (28.0, 28.0),
            Self::Beachball => (28.0, 28.0),
        }
    }

    /// Exact official macOS 27 cursor hotspot `(x, y)` in native `viewBox` points (0.0 px error
    /// relative to Figma `2302:7096` geometry).
    #[inline]
    pub const fn hotspot(self) -> (f32, f32) {
        match self {
            Self::Default => (14.0, 12.982),
            Self::DefaultWithMenuBadge => (14.0, 12.982),
            Self::HandPointing => (14.0, 14.0),
            Self::HandOpen => (14.993, 12.947),
            Self::HandGrabbing => (15.493, 15.706),
            Self::TextCursor => (14.483, 13.31),
            Self::Cross => (14.5, 14.5),
            Self::Move => (15.0, 15.0),
            Self::ResizeLeft => (14.0, 14.0),
            Self::ResizeRight => (14.0, 14.0),
            Self::ResizeUp => (14.0, 14.0),
            Self::ResizeDown => (14.0, 14.0),
            Self::ResizeLeftRight => (14.0, 14.0),
            Self::ResizeUpDown => (14.0, 14.0),
            Self::ResizeNorthSouth => (13.987, 14.009),
            Self::ResizeWestEast => (14.303, 14.217),
            Self::ResizeNorthEastSouthWest => (14.0, 14.0),
            Self::ResizeNorthWestSouthEast => (14.0, 14.0),
            Self::ZoomIn => (15.0, 15.0),
            Self::ZoomOut => (15.0, 15.0),
            Self::Beachball => (14.5, 14.5),
        }
    }

    /// Vector [`rune::Icon`] descriptor for this cursor kind.
    ///
    /// Uses `view = max(native_width, native_height)` with verbatim unshifted Figma coordinates so
    /// rendering at `size = ptr.icon().view` yields 1:1 point parity and exact [`Self::hotspot`].
    #[inline]
    pub const fn icon(self) -> &'static Icon {
        match self {
            Self::Default => &PTR_DEFAULT,
            Self::DefaultWithMenuBadge => &PTR_DEFAULT_MENU,
            Self::HandPointing => &PTR_HAND_POINTING,
            Self::HandOpen => &PTR_HAND_OPEN,
            Self::HandGrabbing => &PTR_HAND_GRABBING,
            Self::TextCursor => &PTR_TEXT_CURSOR,
            Self::Cross => &PTR_CROSS,
            Self::Move => &PTR_MOVE,
            Self::ResizeLeft => &PTR_RESIZE_LEFT,
            Self::ResizeRight => &PTR_RESIZE_RIGHT,
            Self::ResizeUp => &PTR_RESIZE_UP,
            Self::ResizeDown => &PTR_RESIZE_DOWN,
            Self::ResizeLeftRight => &PTR_RESIZE_LR,
            Self::ResizeUpDown => &PTR_RESIZE_UD,
            Self::ResizeNorthSouth => &PTR_RESIZE_NS,
            Self::ResizeWestEast => &PTR_RESIZE_WE,
            Self::ResizeNorthEastSouthWest => &PTR_RESIZE_NESW,
            Self::ResizeNorthWestSouthEast => &PTR_RESIZE_NWSE,
            Self::ZoomIn => &PTR_ZOOM_IN,
            Self::ZoomOut => &PTR_ZOOM_OUT,
            Self::Beachball => &PTR_BEACHBALL,
        }
    }

    /// Complete standalone official SVG document with exact native `viewBox="0 0 W H"` and hex
    /// fills (including `Beachball`'s 6 `<linearGradient>` petals and drop shadow filter).
    #[inline]
    pub const fn svg(self) -> &'static str {
        match self {
            Self::Default => PTR_DEFAULT_SVG,
            Self::DefaultWithMenuBadge => PTR_DEFAULT_MENU_SVG,
            Self::HandPointing => PTR_HAND_POINTING_SVG,
            Self::HandOpen => PTR_HAND_OPEN_SVG,
            Self::HandGrabbing => PTR_HAND_GRABBING_SVG,
            Self::TextCursor => PTR_TEXT_CURSOR_SVG,
            Self::Cross => PTR_CROSS_SVG,
            Self::Move => PTR_MOVE_SVG,
            Self::ResizeLeft => PTR_RESIZE_LEFT_SVG,
            Self::ResizeRight => PTR_RESIZE_RIGHT_SVG,
            Self::ResizeUp => PTR_RESIZE_UP_SVG,
            Self::ResizeDown => PTR_RESIZE_DOWN_SVG,
            Self::ResizeLeftRight => PTR_RESIZE_LR_SVG,
            Self::ResizeUpDown => PTR_RESIZE_UD_SVG,
            Self::ResizeNorthSouth => PTR_RESIZE_NS_SVG,
            Self::ResizeWestEast => PTR_RESIZE_WE_SVG,
            Self::ResizeNorthEastSouthWest => PTR_RESIZE_NESW_SVG,
            Self::ResizeNorthWestSouthEast => PTR_RESIZE_NWSE_SVG,
            Self::ZoomIn => PTR_ZOOM_IN_SVG,
            Self::ZoomOut => PTR_ZOOM_OUT_SVG,
            Self::Beachball => PTR_BEACHBALL_SVG,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};
    use rune::{Color, Cx, Env, Runtime, col, el, row};

    fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
        if let Ok(dir) = std::env::var("MACOS_KIT_BATCH2_QA_DIR") {
            let path = std::path::PathBuf::from(dir).join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(file) = std::fs::File::create(&path) {
                let writer = std::io::BufWriter::new(file);
                let mut enc = png::Encoder::new(writer, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut pw) = enc.write_header() {
                    let _ = pw.write_image_data(rgba);
                }
            }
        }
    }

    #[test]
    fn icons_and_21_pointers_preserve_exact_viewboxes_hotspots_and_no_distortion() {
        assert!(MacIcon::ALL.len() >= 48);
        assert_eq!(PointerKind::ALL.len(), 21);

        // 1. All MacIcon entries rasterize non-empty monochrome glyph coverage.
        for (name, ic) in MacIcon::ALL {
            let cov = rune::text::icon_coverage(ic, 24);
            assert!(
                cov.iter().any(|&a| a > 0),
                "MacIcon {name} ({}) rasterized empty",
                ic.name
            );
        }

        // Verify XMARK_CIRCLE_FILL cuts out a transparent X in the circle center (evenodd hole).
        let xmk_cov = rune::text::icon_coverage(&MacIcon::XMARK_CIRCLE_FILL, 32);
        let center_idx = 16 * 32 + 16;
        assert!(
            xmk_cov[center_idx] < 64,
            "XMARK_CIRCLE_FILL center should be cut out (transparent X), got alpha {}",
            xmk_cov[center_idx]
        );
        // Verify ring around the center is solid.
        let ring_idx = 6 * 32 + 16;
        assert!(
            xmk_cov[ring_idx] > 200,
            "XMARK_CIRCLE_FILL circle body should be solid, got alpha {}",
            xmk_cov[ring_idx]
        );

        // 2. Verify all 21 PointerKinds have exact native viewBoxes, zero translate/scale hacks,
        //    valid hex colors for Kind::Color, and exact official hotspots.
        let mut ts = rune::text::TextSystem::new(&[], ("sans-serif", "monospace"));
        for ptr in PointerKind::ALL {
            let ic = ptr.icon();
            let svg = ptr.svg();
            let (nw, nh) = ptr.native_size();
            let (hx, hy) = ptr.hotspot();

            let expected_vb = format!("viewBox=\"0 0 {} {}\"", nw as u32, nh as u32);
            assert!(
                svg.contains(&expected_vb),
                "{:?} SVG missing exact `{expected_vb}`",
                ptr
            );
            assert!(
                !ic.body.contains("scale(0.8330)") && !ic.body.contains("transform=\"translate("),
                "{:?} must not contain legacy translate/scale distortion",
                ptr
            );
            assert_eq!(
                ic.view,
                nw.max(nh),
                "{:?} Icon::view must equal max(native_size)",
                ptr
            );
            assert!(
                hx >= 0.0 && hx <= nw && hy >= 0.0 && hy <= nh,
                "{:?} hotspot ({hx}, {hy}) outside native_size ({nw}, {nh})",
                ptr
            );
            assert_eq!(
                ts.icon_kind(ic),
                rune::text::IconKind::Color,
                "{:?} must classify as Rune IconKind::Color so resvg preserves black/white/gradients",
                ptr
            );
            let px = ts
                .color_icon(ic, ic.view.round() as u32 * 2, rune::Color::BLACK, false)
                .unwrap_or_else(|| panic!("{:?} failed to rasterize via resvg", ptr));
            let (pw, ph) = px.size();
            assert!(pw > 0 && ph > 0, "{:?} rasterized to 0×0", ptr);
        }

        // Exact non-square native_size & hotspot assertions.
        assert_eq!(PointerKind::Default.native_size(), (28.0, 29.0));
        assert_eq!(PointerKind::Default.hotspot(), (14.0, 12.982));
        assert_eq!(PointerKind::DefaultWithMenuBadge.native_size(), (30.0, 41.0));
        assert_eq!(PointerKind::DefaultWithMenuBadge.hotspot(), (14.0, 12.982));
        assert_eq!(PointerKind::HandPointing.native_size(), (28.0, 31.0));
        assert_eq!(PointerKind::HandPointing.hotspot(), (14.0, 14.0));
        assert_eq!(PointerKind::Beachball.native_size(), (28.0, 28.0));
        assert_eq!(PointerKind::Beachball.hotspot(), (14.5, 14.5));
        assert_eq!(PointerKind::Cross.hotspot(), (14.5, 14.5));
        assert_eq!(PointerKind::ZoomIn.hotspot(), (15.0, 15.0));
        assert_eq!(PointerKind::ResizeLeft.hotspot(), (14.0, 14.0));
        assert_eq!(PointerKind::ResizeRight.hotspot(), (14.0, 14.0));
        assert_eq!(PointerKind::ResizeUp.hotspot(), (14.0, 14.0));
        assert_eq!(PointerKind::ResizeDown.hotspot(), (14.0, 14.0));

        // Beachball must include all 6 official linearGradients + drop shadow filter.
        let bb = PointerKind::Beachball.icon().body;
        assert_eq!(bb.matches("<linearGradient").count(), 6);
        assert!(bb.contains("filter0_d_2302_7074") && bb.contains("0.4049"));
        for stop in [
            "#FFD305", "#FDCF01", "#52CF30", "#3BBD1C", "#14ADF6", "#1191F4",
            "#CA70E1", "#B452CB", "#FF645D", "#FF4332", "#FBB114", "#FF9508",
        ] {
            assert!(bb.contains(stop), "Beachball missing official stop {stop}");
        }

        // Verify all 21 pointer icons build cleanly into Rune elements.
        fn view(_: &(), _: &mut Cx<()>) -> rune::El {
            let mut r = row();
            for ptr in PointerKind::ALL {
                r = r.child(rune::icon(ptr.icon(), ptr.icon().view));
            }
            r
        }
        let mut rt = Runtime::new((), view, (860.0, 60.0), Env::new(true, 1.5));
        rt.frame(0.0);
        assert!(!rt.instances.is_empty());
    }

    #[test]
    fn offscreen_gpu_beachball_renders_6_chromatic_petals_and_drop_shadow() {
        let Some(gpu) = Gpu::test_headless() else {
            eprintln!("macos-kit icons GPU test: skipping (no headless adapter)");
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

        fn view(_: &(), _: &mut Cx<()>) -> rune::El {
            el().w_full()
                .h_full()
                .child(rune::icon(PointerKind::Beachball.icon(), 56.0))
        }
        let mut rt = Runtime::new((), view, (56.0, 56.0), Env::new(false, 1.0));
        rt.set_transparent(true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let target = Offscreen::new(&gpu.device, 56, 56);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);

        // Verify multiple distinct saturated color channels exist (yellow/green/blue/purple/red/orange).
        let mut has_warm = false;
        let mut has_green = false;
        let mut has_blue = false;
        for px in rgba.as_chunks::<4>().0 {
            if px[3] > 180 {
                if px[0] > 200 && px[2] < 100 {
                    has_warm = true;
                }
                if px[1] > 170 && px[0] < 120 && px[2] < 100 {
                    has_green = true;
                }
                if px[2] > 200 && px[0] < 80 {
                    has_blue = true;
                }
            }
        }
        assert!(
            has_warm && has_green && has_blue,
            "Beachball must render saturated warm/green/blue petals (warm={has_warm}, green={has_green}, blue={has_blue})"
        );
        // Circle ends at y=24.5 * 2 = 49px; drop shadow (dy=1, r=2) extends below y=50 with translucent dark alpha.
        let shadow_row = (51 * 56 + 28) * 4;
        assert!(
            rgba[shadow_row + 3] > 5 && rgba[shadow_row + 3] < 160,
            "Beachball drop shadow should be visible below y=49px, got alpha {}",
            rgba[shadow_row + 3]
        );

        // Render an inspectable 21-pointer + control glyph QA contact sheet with hotspot crosshairs!
        fn pointers_sheet_view(_: &(), _: &mut Cx<()>) -> rune::El {
            let mut grid = col().padding(16.0).gap(12.0);
            for chunk in PointerKind::ALL.chunks(7) {
                let mut r = row().gap(12.0);
                for &ptr in chunk {
                    let ic = ptr.icon();
                    let (hx, hy) = ptr.hotspot();
                    // Render each pointer at 2x native point scale with a 1px red crosshair at exact hotspot.
                    let s = 2.0_f32;
                    let cell = el()
                        .size(88.0, 92.0)
                        .radius(10.0)
                        .fill(crate::tokens::colors::srgb_hex(0xD8DCE4, 1.0))
                        .child(el().absolute(4.0, 4.0).child(rune::icon(ic, ic.view * s)))
                        .child(
                            el().absolute(4.0 + hx * s - 4.0, 4.0 + hy * s - 0.5)
                                .size(8.0, 1.0)
                                .fill(crate::tokens::colors::srgb_hex(0xFF2020, 1.0)),
                        )
                        .child(
                            el().absolute(4.0 + hx * s - 0.5, 4.0 + hy * s - 4.0)
                                .size(1.0, 8.0)
                                .fill(crate::tokens::colors::srgb_hex(0xFF2020, 1.0)),
                        );
                    r = r.child(cell);
                }
                grid = grid.child(r);
            }
            let glyphs = row()
                .gap(16.0)
                .child(rune::icon(&MacIcon::CHECKMARK, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::XMARK_CIRCLE_FILL, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::SEARCH, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::CHEVRON_DOWN, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::CHEVRON_UP, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::CHEVRON_RIGHT, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::CHEVRON_LEFT, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::LIST_DISCLOSURE_RIGHT, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::LIST_DISCLOSURE_DOWN, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::LIST_SORT_ASC, 24.0).color(Color::BLACK))
                .child(rune::icon(&MacIcon::LIST_SORT_DESC, 24.0).color(Color::BLACK));
            el().w_full()
                .h_full()
                .fill(crate::tokens::colors::srgb_hex(0xF8F7F4, 1.0))
                .child(grid.child(glyphs))
        }
        let mut sheet_rt = Runtime::new((), pointers_sheet_view, (720.0, 380.0), Env::new(false, 1.5));
        sheet_rt.frame(0.0);
        sheet_rt.frame(1.0 / 60.0);
        let sw = (720.0_f32 * 1.5).round() as u32;
        let sh = (380.0_f32 * 1.5).round() as u32;
        let sheet_target = Offscreen::new(&gpu.device, sw, sh);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &sheet_target,
            &mut sheet_rt,
        );
        let sheet_rgba = sheet_target.read(&gpu.device);
        maybe_save_qa_png("pointers_and_glyphs_150.png", sw, sh, &sheet_rgba);

        if let Some(misses) = precompiled_misses(&gpu.device) {
            assert_eq!(misses, 0);
        }
        if let Some(misses) = macos_optical::precompiled_misses(&gpu.device) {
            assert_eq!(misses, 0);
        }
    }

    #[test]
    fn sun_and_moon_share_24x24_canvas_and_match_rasterized_bbox_center() {
        assert_eq!(MacIcon::SUN.view, 24.0);
        assert_eq!(MacIcon::MOON.view, 24.0);

        let bbox_center = |ic: &Icon, side: u32| -> (f32, f32, u32, u32) {
            let cov = rune::text::icon_coverage(ic, side);
            let (mut min_x, mut max_x) = (side, 0u32);
            let (mut min_y, mut max_y) = (side, 0u32);
            for y in 0..side {
                for x in 0..side {
                    if cov[(y * side + x) as usize] >= 32 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(min_x <= max_x && min_y <= max_y, "{} rasterized empty", ic.name);
            let cx = (min_x as f32 + max_x as f32 + 1.0) * 0.5;
            let cy = (min_y as f32 + max_y as f32 + 1.0) * 0.5;
            (cx, cy, max_x - min_x + 1, max_y - min_y + 1)
        };

        for side in [24u32, 32u32] {
            let half = side as f32 * 0.5;
            let (sun_cx, sun_cy, sun_w, sun_h) = bbox_center(&MacIcon::SUN, side);
            let (moon_cx, moon_cy, moon_w, moon_h) = bbox_center(&MacIcon::MOON, side);
            assert!(
                (sun_cx - half).abs() <= 0.5 && (sun_cy - half).abs() <= 0.5,
                "SUN @ {side}px off-center: ({sun_cx}, {sun_cy}) vs ({half}, {half})"
            );
            assert!(
                (moon_cx - half).abs() <= 0.5 && (moon_cy - half).abs() <= 0.5,
                "MOON @ {side}px off-center: ({moon_cx}, {moon_cy}) vs ({half}, {half})"
            );
            assert!(
                (sun_cx - moon_cx).abs() <= 0.5 && (sun_cy - moon_cy).abs() <= 0.5,
                "SUN ({sun_cx}, {sun_cy}) vs MOON ({moon_cx}, {moon_cy}) center mismatch @ {side}px"
            );
            assert_eq!(moon_w, moon_h, "MOON must have symmetric square bbox @ {side}px");
            assert_eq!(sun_w, sun_h, "SUN must have symmetric square bbox @ {side}px");
        }
    }
}
