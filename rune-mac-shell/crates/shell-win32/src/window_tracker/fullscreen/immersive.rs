//! Immersive gaming / video hide detection (`QUNS_RUNNING_D3D_FULL_SCREEN`, cursor hide/clip).

use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, GetClipCursor, GetCursorInfo, GetForegroundWindow,
    GetSystemMetrics, GetWindowRect, IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::super::geometry::ScreenRectPx;

/// Snapshot of OS signals determining whether exclusive gaming / cursor-hidden movie playback
/// requires the bottom Home Indicator to fade out completely (`opacity = 0.0`, no hit rect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImmersiveHideInput {
    pub is_d3d_fullscreen: bool,
    pub cursor_showing: bool,
    pub cursor_clipped_to_game: bool,
}

impl Default for ImmersiveHideInput {
    fn default() -> Self {
        Self {
            is_d3d_fullscreen: false,
            cursor_showing: true,
            cursor_clipped_to_game: false,
        }
    }
}

/// Pure predicate returning `true` when any immersive condition holds:
/// 1. `QUNS_RUNNING_D3D_FULL_SCREEN`;
/// 2. hardware cursor hidden (`(ci.flags & CURSOR_SHOWING) == 0`);
/// 3. cursor confined to an active game window (`GetClipCursor` < virtual desktop).
#[inline]
pub const fn evaluate_immersive_hide(input: ImmersiveHideInput) -> bool {
    input.is_d3d_fullscreen || !input.cursor_showing || input.cursor_clipped_to_game
}

/// Pure helper deciding whether `clip_rect` confines cursor movement strictly within a subset of
/// `virtual_desktop` (and aligns with `foreground_rect` when available).
#[inline]
pub fn is_clip_rect_confined_to_window(
    clip_rect: ScreenRectPx,
    virtual_desktop: ScreenRectPx,
    foreground_rect: Option<ScreenRectPx>,
) -> bool {
    let vw = virtual_desktop.width();
    let vh = virtual_desktop.height();
    let cw = clip_rect.width();
    let ch = clip_rect.height();
    if vw <= 0 || vh <= 0 || cw <= 0 || ch <= 0 {
        return false;
    }
    let strictly_smaller = cw < vw.saturating_sub(2) || ch < vh.saturating_sub(2);
    if !strictly_smaller {
        return false;
    }
    match foreground_rect {
        Some(fg) if fg.width() > 0 && fg.height() > 0 => {
            const TOL: i32 = 4;
            clip_rect.left >= fg.left.saturating_sub(TOL)
                && clip_rect.top >= fg.top.saturating_sub(TOL)
                && clip_rect.right <= fg.right.saturating_add(TOL)
                && clip_rect.bottom <= fg.bottom.saturating_add(TOL)
        }
        _ => true,
    }
}

/// Samples OS immersive state (`SHQueryUserNotificationState`, `GetCursorInfo`, `GetClipCursor`).
pub fn query_immersive_hide_snapshot(own_hwnds: &[isize]) -> ImmersiveHideInput {
    let is_d3d_fullscreen = unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|quns| quns == QUNS_RUNNING_D3D_FULL_SCREEN);

    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    let cursor_showing = if unsafe { GetCursorInfo(&mut ci) }.is_ok() {
        (ci.flags.0 & CURSOR_SHOWING.0) != 0
    } else {
        true
    };

    let mut cursor_clipped_to_game = false;
    let mut clip = RECT::default();
    if unsafe { GetClipCursor(&mut clip) }.is_ok() {
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let virt = ScreenRectPx::new(
            vx,
            vy,
            vx.saturating_add(vw),
            vy.saturating_add(vh),
        );
        let clip_px = ScreenRectPx::new(clip.left, clip.top, clip.right, clip.bottom);
        let fg = unsafe { GetForegroundWindow() };
        let fg_rect = if !fg.is_invalid()
            && !own_hwnds.contains(&(fg.0 as isize))
            && unsafe { IsWindowVisible(fg) }.as_bool()
        {
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(fg, &mut rc) }.is_ok() {
                Some(ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom))
            } else {
                None
            }
        } else {
            None
        };
        cursor_clipped_to_game = is_clip_rect_confined_to_window(clip_px, virt, fg_rect);
    }

    ImmersiveHideInput {
        is_d3d_fullscreen,
        cursor_showing,
        cursor_clipped_to_game,
    }
}
