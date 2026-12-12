//! Pure `Win+X` chord decision state machine and Start Menu latch suppression input injection.

use std::mem::size_of;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    VK_LWIN, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};

/// Decision produced by [`WinXKeyState::evaluate`] for an incoming low-level keyboard event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinXKeyDecision {
    /// Forward the key event untouched via `CallNextHookEx`.
    PassThrough,
    /// Swallow `X` and trigger the shell `Win+X` action once.
    SwallowAndTrigger,
    /// Swallow auto-repeat or matching key-up for an intercepted `Win+X` without re-triggering.
    SwallowSilent,
}

/// Pure, unit-testable key state machine intercepting physical `Win+X` (with no `Ctrl`/`Alt`/
/// `Shift`) while passing injected events, autorepeats cleanly, and unrelated chords untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WinXKeyState {
    lwin_down: bool,
    rwin_down: bool,
    swallowed_x_down: bool,
}

impl WinXKeyState {
    const VK_X_U32: u32 = b'X' as u32;

    /// Evaluates one low-level keyboard transition.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &mut self,
        msg: u32,
        vk: u32,
        is_injected: bool,
        ctrl_down: bool,
        alt_down: bool,
        shift_down: bool,
        async_win_down: bool,
    ) -> WinXKeyDecision {
        if is_injected {
            return WinXKeyDecision::PassThrough;
        }
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if vk == u32::from(VK_LWIN.0) {
            if is_down {
                self.lwin_down = true;
            } else if is_up {
                self.lwin_down = false;
            }
            return WinXKeyDecision::PassThrough;
        }
        if vk == u32::from(VK_RWIN.0) {
            if is_down {
                self.rwin_down = true;
            } else if is_up {
                self.rwin_down = false;
            }
            return WinXKeyDecision::PassThrough;
        }

        if !async_win_down {
            // Reconcile lost `WM_KEYUP` across secure desktops (`Win+L` lock screen / UAC prompt)
            // so plain `'X'` typing after unlock is never swallowed as a ghost `Win+X` chord.
            self.lwin_down = false;
            self.rwin_down = false;
        }

        if vk != Self::VK_X_U32 {
            return WinXKeyDecision::PassThrough;
        }

        if is_up {
            if self.swallowed_x_down {
                self.swallowed_x_down = false;
                return WinXKeyDecision::SwallowSilent;
            }
            return WinXKeyDecision::PassThrough;
        }

        if !is_down {
            return WinXKeyDecision::PassThrough;
        }

        let win_down = self.lwin_down || self.rwin_down || async_win_down;
        if win_down && !ctrl_down && !alt_down && !shift_down {
            if !self.swallowed_x_down {
                self.swallowed_x_down = true;
                WinXKeyDecision::SwallowAndTrigger
            } else {
                WinXKeyDecision::SwallowSilent
            }
        } else {
            WinXKeyDecision::PassThrough
        }
    }
}

/// Suppresses the Windows Start Menu latch that normally triggers when releasing `Win` after a
/// swallowed `Win+X` chord by emitting a harmless unassigned virtual-key (`0xFF`) key-up event.
pub(super) fn inject_win_menu_mask_keyup() {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0xFF),
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: Single well-formed keyboard input struct matching `size_of::<INPUT>()`.
    unsafe {
        let _ = SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_l_secure_desktop_stuck_lwin_clears_when_async_win_is_up() {
        let mut st = WinXKeyState::default();
        // Press LWin, then press L (entering Winlogon lock screen; LWin key-up is never delivered).
        assert_eq!(
            st.evaluate(WM_KEYDOWN, u32::from(VK_LWIN.0), false, false, false, false, true),
            WinXKeyDecision::PassThrough
        );
        assert_eq!(
            st.evaluate(WM_KEYDOWN, u32::from(b'L'), false, false, false, false, true),
            WinXKeyDecision::PassThrough
        );
        // After unlock, physical Win key is up (`async_win_down == false`); typing `'X'` must pass through!
        assert_eq!(
            st.evaluate(WM_KEYDOWN, u32::from(b'X'), false, false, false, false, false),
            WinXKeyDecision::PassThrough
        );
        // Real physical Win+X still triggers normally.
        assert_eq!(
            st.evaluate(WM_KEYDOWN, u32::from(VK_LWIN.0), false, false, false, false, true),
            WinXKeyDecision::PassThrough
        );
        assert_eq!(
            st.evaluate(WM_KEYDOWN, u32::from(b'X'), false, false, false, false, true),
            WinXKeyDecision::SwallowAndTrigger
        );
        assert_eq!(
            st.evaluate(WM_KEYUP, u32::from(b'X'), false, false, false, false, true),
            WinXKeyDecision::SwallowSilent
        );
    }
}
