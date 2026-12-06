//! System-wide setting / display change classification for interactive surface subclasses.

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION, SPI_SETUIEFFECTS,
    SPI_SETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
/// Display or DPI environment change observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayChangeKind {
    DpiChanged,
    DisplayChange,
    SettingChangeWorkArea,
}

/// Classification of a `WM_SETTINGCHANGE` broadcast observed by [`MenuSurfaceSubclass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChangeKind {
    /// `SPI_SETCLIENTAREAANIMATION` (`0x1043`): Windows animation / Reduce Motion toggle.
    ClientAreaAnimation,
    /// `SPI_SETANIMATION` (`0x0049`): Windows window minimize/maximize animation
    /// (`ANIMATIONINFO.iMinAnimate`).
    WindowAnimation,
    /// `SPI_SETWORKAREA` (`0x002F`): monitor work-area change.
    WorkArea,
    /// Any other `SPI_*` action or `0` (string-keyed area broadcast).
    Other(u32),
}

/// System-wide setting change payload forwarded from `WM_SETTINGCHANGE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChangeEvent {
    pub action: u32,
    pub area: Option<String>,
    pub kind: SettingChangeKind,
}

impl SettingChangeEvent {
    /// Classifies a raw `(wParam, area)` `WM_SETTINGCHANGE` broadcast into a [`SettingChangeEvent`].
    pub fn from_raw(action: u32, area: Option<String>) -> Self {
        let kind = if action == SPI_SETCLIENTAREAANIMATION.0 {
            SettingChangeKind::ClientAreaAnimation
        } else if action == SPI_SETANIMATION.0 {
            SettingChangeKind::WindowAnimation
        } else if action == SPI_SETWORKAREA.0 {
            SettingChangeKind::WorkArea
        } else {
            SettingChangeKind::Other(action)
        };
        Self { action, area, kind }
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows window/client-area animation
    /// preferences (`SPI_SETCLIENTAREAANIMATION` `0x1043`, `SPI_SETANIMATION` `0x0049`,
    /// `SPI_SETUIEFFECTS` `0x103F`, `"WindowMetrics"`, `"VisualEffects"`, `"Accessibility"`,
    /// `"Policy"`, or a generic `wParam == 0` broadcast with null/empty `lParam` area).
    ///
    /// Upper layers use this predicate to refresh `are_window_animations_disabled()` strictly on
    /// `WM_SETTINGCHANGE` events with zero polling.
    pub fn affects_window_animations(&self) -> bool {
        if matches!(
            self.kind,
            SettingChangeKind::ClientAreaAnimation | SettingChangeKind::WindowAnimation
        ) || self.action == SPI_SETCLIENTAREAANIMATION.0
            || self.action == SPI_SETANIMATION.0
            || self.action == SPI_SETUIEFFECTS.0
        {
            return true;
        }
        // Generic `WM_SETTINGCHANGE(wParam = 0, lParam = NULL / "")` broadcast signals a broad
        // system-settings refresh where callers should re-query animation parameters.
        if self.action == 0 && self.area.as_deref().is_none_or(str::is_empty) {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some("windowmetrics" | "visualeffects" | "accessibility" | "policy")
        )
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows animation / Reduce Motion state.
    ///
    /// Backward-compatible predicate delegating to [`Self::affects_window_animations`], so
    /// existing listeners also receive `SPI_SETANIMATION` (`0x0049`), `"WindowMetrics"`, and
    /// generic `wParam == 0` broadcasts without polling.
    pub fn affects_reduce_motion(&self) -> bool {
        self.affects_window_animations()
    }

    /// Returns `true` if this `WM_SETTINGCHANGE` may alter Windows Transparency Effects or High
    /// Contrast (`Reduce Transparency`).
    pub fn affects_reduce_transparency(&self) -> bool {
        // `SPI_SETHIGHCONTRAST` (`0x0043`).
        if self.action == 0x0043 {
            return true;
        }
        matches!(
            self.area.as_deref().map(str::to_ascii_lowercase).as_deref(),
            Some(
                "immersivecolorset"
                    | "visualeffects"
                    | "accessibility"
                    | "policy"
                    | "personalize"
            )
        )
    }
}

/// Queries Windows `SPI_GETCLIENTAREAANIMATION` (`true` = animations enabled, `false` = Reduce Motion).
pub fn is_client_area_animation_enabled() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: `SystemParametersInfoW` writes a `BOOL` (`i32`) into `enabled`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() { enabled != 0 } else { true }
}

