//! Frame-0 overlay transition builders and atomic route-switch overlay dismissal.

use rune::{Anim, Curve, Easing, Effect, Spring, SpringPair, Transition, Vec2};

use crate::motion::{MacMotion, REDUCE_MOTION_DEFAULT_FADE_MS, SPRING_SHEET};

use super::focus_anchor::FocusManager;
use super::instance_state::{MenuInstanceState, SaveDialogInstanceState};

/// Hover dwell duration (`140 ms`) before a cascading submenu auto-opens when hovering a parent
/// menu item with a `▸` submenu arrow.
pub const SUBMENU_HOVER_OPEN_DELAY_MS: u64 = 140;

/// Native AppKit menu / pop-up dropdown linear close fade-out duration (`90 ms`).
pub const MENU_CLOSE_FADE_MS: u64 = 90;
/// Native AppKit menu / pop-up dropdown linear close fade-out duration in seconds (`0.090 s`).
pub const MENU_CLOSE_FADE_SECS: f32 = 0.090;

/// Frame-0 locked whole-layer entrance alpha (`1.0`) for floating glass panels (`MacPopover`,
/// `MacAlert`, `MacSaveDialog`, `MacSheet`, `MacNotificationBanner`, `MacMiniHud`).
///
/// Why `1.0` instead of `0.82` on Frame 0: Rune composites `El::liquid_glass` directly onto the
/// linear-light framebuffer (`liquid_glass.wgsl`), so any Frame-0 layer alpha `< 1.0` (e.g. `0.82`)
/// leaves `(1 - 0.82) = 0.18` linear weight of the unblurred white page heading beneath it, which
/// sRGB-encodes to `~121/255` (~48%) readable sharp text bleed-through. Locking Frame-0 opacity at
/// `1.0` while running the `110 ms` anchor micro-scale (`0.96 -> 1.0`) / sheet slide (`-18 -> 0`)
/// guarantees `0.0%` sharp glyph bleed-through from the very first presented frame.
pub const OVERLAY_PANEL_ENTER_ALPHA: f32 = 1.0;
/// Frame-0 anchor micro-scale (`0.96 -> 1.0`) for floating panels (`MacPopover`, `MacAlert`,
/// `MacSaveDialog`).
pub const OVERLAY_PANEL_ENTER_SCALE: f32 = 0.96;
/// Fast snappy entrance duration (`110 ms`) for premultiplied whole-layer overlay reveals.
pub const OVERLAY_PANEL_ENTER_SECS: f32 = 0.110;
/// Crisp linear/ease-in dismissal fade duration (`90 ms`) for floating overlays.
pub const OVERLAY_PANEL_EXIT_SECS: f32 = 0.090;
/// Vertical slide distance (`-18 DIP -> 0`) for `MacSheet` sliding flush out from `titlebar_height`.
pub const SHEET_SLIDE_OFFSET_Y_DIP: f32 = -18.0;

/// Native AppKit Frame-0 menu transition for `MacMenu`, `ContextMenu`, `MacPopUpButton` dropdown,
/// `MacPullDownButton` dropdown, and `MacTooltip`:
/// - Open: instantaneous `100%` material density on Frame 0 (`Effect::IDENTITY` + `Anim::INSTANT`,
///   ZERO slow fade-in).
/// - Close: `90 ms` linear fade-out (`75 ms` linear under `reduce_motion`).
pub fn menu_overlay_transition(reduce_motion: bool) -> (Transition, Anim, Anim) {
    let exit_secs = if reduce_motion {
        REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0
    } else {
        MENU_CLOSE_FADE_SECS
    };
    let tr = Transition {
        insertion: Effect::IDENTITY,
        removal: Effect::opacity(0.0),
        pop_layout: true,
        springs: SpringPair::new(Spring::NONE, Spring::new(exit_secs, 0.0)),
    };
    let enter = Anim::INSTANT;
    let exit: Anim = Curve::tween(exit_secs, Easing::LINEAR).into();
    (tr, enter, exit)
}

/// Pre-composited Frame-0 transition for `MacPopover`, `MacAlert`, `MacSaveDialog`,
/// `MacNotificationBanner`, and `MacMiniHud`:
/// - Open: locked `1.0` whole-layer opacity (`OVERLAY_PANEL_ENTER_ALPHA`, keeping `in_layer = false`
///   so Rune's backdrop blur runs at 100% sigma with 0.0% linear-space bleed on Frame 0) combined
///   with `110 ms` anchor micro-scale (`0.96 -> 1.0`, critically damped snappy spring).
/// - Close: `90 ms` fade-out with anchor micro-scale (`<= 75 ms` pure opacity fade under
///   `reduce_motion`, snapping cleanly on open).
pub fn panel_overlay_transition(anchor: Vec2, reduce_motion: bool) -> (Transition, Anim, Anim) {
    let scale = if reduce_motion {
        1.0
    } else {
        OVERLAY_PANEL_ENTER_SCALE
    };
    let rm_secs = REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0;
    let insertion = Effect {
        opacity: OVERLAY_PANEL_ENTER_ALPHA,
        scale,
        anchor,
        ..Effect::IDENTITY
    };
    let removal = Effect {
        opacity: 0.0,
        scale,
        anchor,
        ..Effect::IDENTITY
    };
    let enter_spring = if reduce_motion {
        Spring::NONE
    } else {
        Spring::new(OVERLAY_PANEL_ENTER_SECS, 0.0)
    };
    let exit_secs = if reduce_motion {
        rm_secs
    } else {
        OVERLAY_PANEL_EXIT_SECS
    };
    let tr = Transition {
        insertion,
        removal,
        pop_layout: true,
        springs: SpringPair::new(enter_spring, Spring::new(exit_secs, 0.0)),
    };
    let enter: Anim = if reduce_motion {
        Anim::INSTANT
    } else {
        enter_spring.into()
    };
    let exit: Anim = Curve::tween(exit_secs, Easing::EASE_IN).into();
    (tr, enter, exit)
}

/// Pre-composited Frame-0 slide-down transition for `MacSheet` emerging flush from `titlebar_height`:
/// - Open: slides smoothly from `-18 DIP -> 0` at locked `1.0` whole-layer opacity
///   (`OVERLAY_PANEL_ENTER_ALPHA`, 100% Tier-3 frosted backdrop density from Frame 0).
/// - Under `reduce_motion`: suppresses spatial slide, snaps on open, and fades cleanly within
///   `<= 75 ms` on close.
pub fn sheet_overlay_transition(reduce_motion: bool) -> (Transition, Anim, Anim) {
    let rm_secs = REDUCE_MOTION_DEFAULT_FADE_MS as f32 / 1000.0;
    let offset = if reduce_motion {
        Vec2::ZERO
    } else {
        Vec2::new(0.0, SHEET_SLIDE_OFFSET_Y_DIP)
    };
    let insertion = Effect {
        opacity: OVERLAY_PANEL_ENTER_ALPHA,
        offset,
        ..Effect::IDENTITY
    };
    let removal = Effect {
        opacity: 0.0,
        offset,
        ..Effect::IDENTITY
    };
    let spring = MacMotion::resolve(SPRING_SHEET, reduce_motion);
    let enter_spring = if reduce_motion { Spring::NONE } else { spring };
    let exit_secs = if reduce_motion { rm_secs } else { 0.16 };
    let tr = Transition {
        insertion,
        removal,
        pop_layout: true,
        springs: SpringPair::new(enter_spring, Spring::new(exit_secs, 0.0)),
    };
    let enter: Anim = if reduce_motion {
        Anim::INSTANT
    } else {
        enter_spring.into()
    };
    let exit: Anim = if reduce_motion {
        Curve::tween(rm_secs, Easing::LINEAR).into()
    } else {
        Curve::tween(exit_secs, Easing::EASE_IN).into()
    };
    (tr, enter, exit)
}

/// Signals the optical backdrop pipeline on the exact Frame 0 when an overlay transitions to open
/// so Pass 1A/1B capture & blur execute freshly without stale cached page textures.
#[inline]
pub fn notify_overlay_opened() -> u64 {
    crate::optical::invalidate_backdrop_caches()
}

/// Dismisses all transient in-page overlay controllers (`MenuInstanceState`,
/// `SaveDialogInstanceState`, and optional `FocusManager`) on atomic route switches (Module 4) and
/// invalidates stale backdrop caches.
pub fn dismiss_all_page_overlays(
    menus: &mut [&mut MenuInstanceState],
    save_dialogs: &mut [&mut SaveDialogInstanceState],
    focus: Option<&mut FocusManager>,
) -> u64 {
    for menu in menus {
        menu.reset_transient();
    }
    for dlg in save_dialogs {
        dlg.close_popup();
    }
    if let Some(fm) = focus {
        fm.blur();
    }
    crate::optical::invalidate_backdrop_caches()
}
