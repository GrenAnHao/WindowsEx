//! Centralized color tokens for the global Settings window (`shell-ui::settings_window`).
//!
//! All `srgb_rgba(...)` literals for Settings remain confined to `colors/` per Gate 20.

use rune::Color;

use super::srgb_rgba;

#[inline]
pub fn settings_sidebar_bg(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(26, 28, 34, 0.98)
        } else {
            srgb_rgba(238, 240, 245, 0.98)
        }
    } else if dark {
        srgb_rgba(20, 22, 28, 0.36)
    } else {
        srgb_rgba(244, 246, 250, 0.56)
    }
}

#[inline]
pub fn settings_sidebar_divider(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.10)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

#[inline]
pub fn settings_sidebar_active_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

#[inline]
pub fn settings_sidebar_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.08)
    } else {
        srgb_rgba(0, 0, 0, 0.045)
    }
}

#[inline]
pub fn settings_row_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.065)
    } else {
        srgb_rgba(0, 0, 0, 0.04)
    }
}

#[inline]
pub fn settings_card_fill(dark: bool, reduce_transparency: bool) -> Color {
    if reduce_transparency {
        if dark {
            srgb_rgba(38, 40, 48, 0.98)
        } else {
            srgb_rgba(255, 255, 255, 0.98)
        }
    } else if dark {
        Color::WHITE.alpha(0.065)
    } else {
        srgb_rgba(255, 255, 255, 0.62)
    }
}

#[inline]
pub fn settings_card_border(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.10)
    } else {
        srgb_rgba(0, 0, 0, 0.08)
    }
}

#[inline]
pub fn settings_card_divider(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.075)
    } else {
        srgb_rgba(0, 0, 0, 0.06)
    }
}

#[inline]
pub fn settings_control_track_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.10)
    } else {
        srgb_rgba(0, 0, 0, 0.06)
    }
}

#[inline]
pub fn settings_segment_active_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.20)
    } else {
        srgb_rgba(255, 255, 255, 0.96)
    }
}

#[inline]
pub fn settings_toggle_off_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.22)
    } else {
        srgb_rgba(0, 0, 0, 0.16)
    }
}

#[inline]
pub fn settings_close_dot_fill() -> Color {
    srgb_rgba(255, 95, 87, 1.0)
}

#[inline]
pub fn settings_close_dot_hover_fill() -> Color {
    srgb_rgba(255, 72, 64, 1.0)
}

#[inline]
pub fn settings_close_dot_border() -> Color {
    srgb_rgba(224, 68, 62, 0.55)
}

#[inline]
pub fn settings_reset_button_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.08)
    } else {
        srgb_rgba(0, 0, 0, 0.05)
    }
}

#[inline]
pub fn settings_reset_button_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.14)
    } else {
        srgb_rgba(0, 0, 0, 0.09)
    }
}

#[inline]
pub fn settings_primary_action_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(10, 132, 255, 0.16)
    } else {
        srgb_rgba(0, 122, 255, 0.12)
    }
}

#[inline]
pub fn settings_primary_action_hover_fill(dark: bool) -> Color {
    if dark {
        srgb_rgba(10, 132, 255, 0.25)
    } else {
        srgb_rgba(0, 122, 255, 0.19)
    }
}

#[inline]
pub fn settings_primary_action_border(dark: bool) -> Color {
    if dark {
        srgb_rgba(64, 156, 255, 0.30)
    } else {
        srgb_rgba(0, 122, 255, 0.24)
    }
}

#[inline]
pub fn settings_diag_status_color(dark: bool) -> Color {
    if dark {
        srgb_rgba(155, 215, 255, 1.0)
    } else {
        srgb_rgba(0, 88, 195, 1.0)
    }
}

#[inline]
pub fn settings_stepper_btn_fill(dark: bool, enabled: bool) -> Color {
    if !enabled {
        return if dark {
            Color::WHITE.alpha(0.04)
        } else {
            srgb_rgba(0, 0, 0, 0.03)
        };
    }
    if dark {
        Color::WHITE.alpha(0.12)
    } else {
        srgb_rgba(255, 255, 255, 0.88)
    }
}

#[inline]
pub fn settings_stepper_btn_hover_fill(dark: bool) -> Color {
    if dark {
        Color::WHITE.alpha(0.20)
    } else {
        srgb_rgba(255, 255, 255, 1.0)
    }
}
