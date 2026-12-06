use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindow, PostMessageW, SC_RESTORE, SW_RESTORE, ShowWindowAsync, WM_SYSCOMMAND,
};

use crate::window_tracker::activate_non_minimized_hwnd;
use crate::{Result, ShellWin32Error};

use super::decision::{DockClickAction, DockClickInput, DockClickOutcome, decide_dock_click};

/// Reason why [`restore_minimized_window_atomic_with`] fell back from
/// `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)` to single `ShowWindowAsync(SW_RESTORE)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreFallbackReason {
    /// `PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)` returned an explicit error (e.g. UIPI
    /// `ERROR_ACCESS_DENIED` or full message queue).
    PostMessageFailed,
    /// `IsHungAppWindow(hwnd)` reported the target window's message queue is hung.
    HungWindow,
}

/// Outcome of executing the single-command atomic window restore sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicRestoreOutcome {
    /// Window was already non-minimized (`IsIconic == false`): activated without sending any
    /// `SC_RESTORE` or `SW_RESTORE` command.
    AlreadyRestoredFocused,
    /// Sent a single `PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0)` after
    /// `AllowSetForegroundWindow(owner_pid)` with zero `ShowWindow`/`ShowWindowAsync` calls.
    SysCommandRestore,
    /// Fell back to a single `ShowWindowAsync(hwnd, SW_RESTORE)` strictly because
    /// `IsHungAppWindow(hwnd)` was true or `PostMessageW` failed (never firing both).
    FallbackShowWindowAsync { reason: RestoreFallbackReason },
}

/// Single-step mockable Win32 hook trait for deterministic unit testing of the atomic window
/// restore sequence (`IsIconic` -> `AllowSetForegroundWindow` -> single `PostMessageW(SC_RESTORE)`
/// -> strict error/hung fallback `ShowWindowAsync(SW_RESTORE)`).
pub trait AtomicRestoreOps {
    fn is_window(&self, hwnd: isize) -> bool;
    fn is_iconic(&self, hwnd: isize) -> bool;
    fn window_owner_pid(&self, hwnd: isize) -> u32;
    fn is_hung_app_window(&self, hwnd: isize) -> bool;
    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool;
    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()>;
    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()>;
    fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()>;
}

/// Production Win32 implementation of [`AtomicRestoreOps`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AtomicRestoreOps;

impl AtomicRestoreOps for Win32AtomicRestoreOps {
    fn is_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
    }

    fn is_iconic(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsIconic(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn window_owner_pid(&self, hwnd: isize) -> u32 {
        if hwnd == 0 {
            return 0;
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
        }
        pid
    }

    fn is_hung_app_window(&self, hwnd: isize) -> bool {
        hwnd != 0 && unsafe { IsHungAppWindow(HWND(hwnd as *mut c_void)) }.as_bool()
    }

    fn allow_set_foreground_window(&mut self, owner_pid: u32) -> bool {
        let target_pid = if owner_pid != 0 { owner_pid } else { ASFW_ANY };
        unsafe { AllowSetForegroundWindow(target_pid) }.is_ok()
    }

    fn post_syscommand_restore(&mut self, hwnd: isize) -> Result<()> {
        unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut c_void)),
                WM_SYSCOMMAND,
                WPARAM(SC_RESTORE as usize),
                LPARAM(0),
            )
        }
        .map_err(|e| ShellWin32Error::win32("PostMessageW(WM_SYSCOMMAND, SC_RESTORE)", e))
    }

    fn show_window_async_restore(&mut self, hwnd: isize) -> Result<()> {
        let ok = unsafe { ShowWindowAsync(HWND(hwnd as *mut c_void), SW_RESTORE) }.as_bool();
        if ok {
            Ok(())
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "ShowWindowAsync(SW_RESTORE) returned FALSE for HWND {hwnd:#x}"
            )))
        }
    }

    fn activate_non_minimized_window(&mut self, hwnd: isize) -> Result<()> {
        activate_non_minimized_hwnd(HWND(hwnd as *mut c_void));
        Ok(())
    }
}

/// Executes the standard single-command atomic restore sequence through `ops`:
/// 1. Verify `is_iconic(hwnd) == true` (if non-minimized, only activate — never send restore).
/// 2. Call `allow_set_foreground_window(owner_pid)` to grant foreground activation permission.
/// 3. If `!is_hung_app_window(hwnd)`, send **a single** `PostMessageW(WM_SYSCOMMAND, SC_RESTORE)`
///    and return immediately on success (zero `ShowWindow`/`ShowWindowAsync` calls).
/// 4. Strictly if `is_hung_app_window(hwnd)` is true OR `PostMessageW` returns an error, fall back
///    to a single `ShowWindowAsync(SW_RESTORE)` (never firing both commands on a responsive window).
pub fn restore_minimized_window_atomic_with<O: AtomicRestoreOps + ?Sized>(
    ops: &mut O,
    hwnd: isize,
) -> Result<AtomicRestoreOutcome> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    if !ops.is_window(hwnd) {
        return Err(ShellWin32Error::NotFound(format!(
            "HWND {hwnd:#x} is not a valid window"
        )));
    }
    if !ops.is_iconic(hwnd) {
        ops.activate_non_minimized_window(hwnd)?;
        return Ok(AtomicRestoreOutcome::AlreadyRestoredFocused);
    }

    let owner_pid = ops.window_owner_pid(hwnd);
    let _ = ops.allow_set_foreground_window(owner_pid);

    if ops.is_hung_app_window(hwnd) {
        ops.show_window_async_restore(hwnd)?;
        return Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow,
        });
    }

    match ops.post_syscommand_restore(hwnd) {
        Ok(()) => Ok(AtomicRestoreOutcome::SysCommandRestore),
        Err(_) => {
            ops.show_window_async_restore(hwnd)?;
            Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::PostMessageFailed,
            })
        }
    }
}

/// Production single-command atomic restore for a live Win32 `HWND`.
///
/// Replaces the legacy `ShowWindow(SW_RESTORE) + PostMessageW(SC_RESTORE)` double-fire race so
/// maximized (`WPF_RESTORETOMAXIMIZED`) and normal windows restore in one clean transition.
pub fn restore_minimized_window_atomic(hwnd: isize) -> Result<AtomicRestoreOutcome> {
    restore_minimized_window_atomic_with(&mut Win32AtomicRestoreOps, hwnd)
}

/// Abstraction over Win32 window management side effects for pure-mockable Dock click execution.
pub trait WindowActionOps {
    fn launch_app(&mut self, path: &Path) -> Result<()>;
    fn reveal_in_explorer(&mut self, path: &Path) -> Result<()>;
    fn unhide_windows(&mut self, hwnds: &[isize]) -> Result<()>;
    fn hide_app_windows(&mut self, app_id: &str, hwnds: &[isize]) -> Result<()>;
    fn minimize_app_windows(&mut self, hwnds: &[isize]) -> Result<()>;
    fn bring_to_front_preserving_z_order(&mut self, hwnds_back_to_front: &[isize]) -> Result<()>;
    fn focus_window(&mut self, hwnd: isize) -> Result<()>;
    fn restore_minimized_window(&mut self, hwnd: isize) -> Result<()>;
    fn switch_to_previous_app(
        &mut self,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
        focus_hwnd: Option<isize>,
    ) -> Result<()>;

    /// Optional single-step hook: returns whether `hwnd` is currently minimized (`IsIconic`).
    fn is_window_iconic(&self, _hwnd: isize) -> bool {
        true
    }

    /// Optional single-step hook: returns the owning process ID (`GetWindowThreadProcessId`).
    fn window_owner_pid(&self, _hwnd: isize) -> u32 {
        0
    }

    /// Optional single-step hook: returns whether `hwnd` is hung (`IsHungAppWindow`).
    fn is_hung_app_window(&self, _hwnd: isize) -> bool {
        false
    }

    /// Optional single-step hook: grants foreground permission (`AllowSetForegroundWindow`).
    fn allow_set_foreground_window(&mut self, _owner_pid: u32) -> bool {
        true
    }

    /// Optional single-step hook: posts single `WM_SYSCOMMAND(SC_RESTORE)` to `hwnd`.
    fn post_syscommand_restore(&mut self, _hwnd: isize) -> Result<()> {
        Ok(())
    }

    /// Optional single-step hook: fallback single `ShowWindowAsync(SW_RESTORE)` to `hwnd`.
    fn show_window_async_restore(&mut self, _hwnd: isize) -> Result<()> {
        Ok(())
    }
}

/// Executes the standard single-command atomic restore sequence against any [`WindowActionOps`]
/// implementation's single-step hooks (useful for testing `WindowActionOps` mocks end-to-end).
pub fn execute_atomic_restore_via_window_ops<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    hwnd: isize,
) -> Result<AtomicRestoreOutcome> {
    if hwnd == 0 {
        return Err(ShellWin32Error::InvalidState("null HWND".into()));
    }
    if !ops.is_window_iconic(hwnd) {
        ops.focus_window(hwnd)?;
        return Ok(AtomicRestoreOutcome::AlreadyRestoredFocused);
    }
    let owner_pid = ops.window_owner_pid(hwnd);
    let _ = ops.allow_set_foreground_window(owner_pid);
    if ops.is_hung_app_window(hwnd) {
        ops.show_window_async_restore(hwnd)?;
        return Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
            reason: RestoreFallbackReason::HungWindow,
        });
    }
    match ops.post_syscommand_restore(hwnd) {
        Ok(()) => Ok(AtomicRestoreOutcome::SysCommandRestore),
        Err(_) => {
            ops.show_window_async_restore(hwnd)?;
            Ok(AtomicRestoreOutcome::FallbackShowWindowAsync {
                reason: RestoreFallbackReason::PostMessageFailed,
            })
        }
    }
}

fn execute_leaf_action<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    action: &DockClickAction,
    outcome: &mut DockClickOutcome,
) -> Result<()> {
    match action {
        DockClickAction::LaunchApp {
            path,
            should_bounce,
        }
        | DockClickAction::ReopenEmptyRunningApp {
            path,
            should_bounce,
        } => {
            outcome.should_bounce = *should_bounce;
            if let Some(target) = path {
                ops.launch_app(target)?;
                outcome.launched_path = Some(target.clone());
            } else {
                return Err(ShellWin32Error::NotFound(
                    "no launch_path or exe_path available to launch".into(),
                ));
            }
        }
        DockClickAction::ActivateAppPreservingZOrder {
            unhide_hwnds,
            z_order_back_to_front,
            focus_hwnd,
        } => {
            if !unhide_hwnds.is_empty() {
                ops.unhide_windows(unhide_hwnds)?;
                outcome.unhidden_hwnds.extend_from_slice(unhide_hwnds);
            }
            if !z_order_back_to_front.is_empty() {
                ops.bring_to_front_preserving_z_order(z_order_back_to_front)?;
                outcome.z_ordered_hwnds.extend_from_slice(z_order_back_to_front);
            }
            ops.focus_window(*focus_hwnd)?;
            outcome.focused_hwnd = Some(*focus_hwnd);
        }
        DockClickAction::MinimizeForegroundApp {
            primary_hwnd,
            all_hwnds,
        } => {
            if *primary_hwnd != 0
                && all_hwnds.len() > 1
                && all_hwnds.last().copied() != Some(*primary_hwnd)
            {
                let mut reordered: Vec<isize> = all_hwnds
                    .iter()
                    .copied()
                    .filter(|&h| h != 0 && h != *primary_hwnd)
                    .collect();
                reordered.push(*primary_hwnd);
                ops.minimize_app_windows(&reordered)?;
                outcome.minimized_calls += reordered.len();
            } else {
                ops.minimize_app_windows(all_hwnds)?;
                outcome.minimized_calls += all_hwnds.len();
            }
            outcome.focused_hwnd = Some(*primary_hwnd);
        }
        DockClickAction::ReopenForegroundNoOp { front_hwnd } => {
            outcome.focused_hwnd = *front_hwnd;
        }
        DockClickAction::RestoreMostRecentlyMinimized { hwnd } => {
            ops.restore_minimized_window(*hwnd)?;
            outcome.restored_hwnds.push(*hwnd);
            outcome.focused_hwnd = Some(*hwnd);
        }
        DockClickAction::RevealInExplorer { path } => {
            if let Some(target) = path {
                ops.reveal_in_explorer(target)?;
                outcome.revealed_path = Some(target.clone());
            } else {
                return Err(ShellWin32Error::NotFound(
                    "no exe_path or launch_path available to reveal".into(),
                ));
            }
        }
        DockClickAction::HideForegroundAndSwitchPrevious {
            app_id,
            hide_hwnds,
            previous_unhide_hwnds,
            previous_z_order_back_to_front,
            previous_focus_hwnd,
        } => {
            if !hide_hwnds.is_empty() {
                ops.hide_app_windows(app_id, hide_hwnds)?;
                outcome.hidden_hwnds.extend_from_slice(hide_hwnds);
            }
            if !previous_unhide_hwnds.is_empty()
                || !previous_z_order_back_to_front.is_empty()
                || previous_focus_hwnd.is_some()
            {
                ops.switch_to_previous_app(
                    previous_unhide_hwnds,
                    previous_z_order_back_to_front,
                    *previous_focus_hwnd,
                )?;
                outcome.unhidden_hwnds.extend_from_slice(previous_unhide_hwnds);
                outcome
                    .z_ordered_hwnds
                    .extend_from_slice(previous_z_order_back_to_front);
                outcome.focused_hwnd = *previous_focus_hwnd;
            }
        }
        DockClickAction::SingleAppFocus {
            target_action,
            hide_others,
        } => {
            execute_leaf_action(ops, target_action, outcome)?;
            for (other_app_id, hwnds) in hide_others {
                if !hwnds.is_empty() {
                    ops.hide_app_windows(other_app_id, hwnds)?;
                    outcome.hidden_hwnds.extend_from_slice(hwnds);
                }
            }
        }
    }
    Ok(())
}

/// Evaluates [`decide_dock_click`] and executes the resulting action through `ops`.
pub fn execute_dock_click<O: WindowActionOps + ?Sized>(
    ops: &mut O,
    input: &DockClickInput,
) -> Result<DockClickOutcome> {
    let action = decide_dock_click(input);
    let mut outcome = DockClickOutcome {
        action: action.clone(),
        should_bounce: false,
        minimized_calls: 0,
        cycled_calls: 0,
        restored_hwnds: Vec::new(),
        hidden_hwnds: Vec::new(),
        unhidden_hwnds: Vec::new(),
        z_ordered_hwnds: Vec::new(),
        focused_hwnd: None,
        launched_path: None,
        revealed_path: None,
    };
    execute_leaf_action(ops, &action, &mut outcome)?;
    Ok(outcome)
}
