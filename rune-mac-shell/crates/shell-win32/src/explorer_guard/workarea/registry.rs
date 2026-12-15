use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, Once, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::System::Threading::GetCurrentThreadId;

#[derive(Default)]
pub(in crate::explorer_guard) struct RestoreRegistry {
    pub(in crate::explorer_guard) hidden_hwnds: Vec<isize>,
    pub(in crate::explorer_guard) cloaked_tray_baselines:
        HashMap<isize, super::super::tray_cloak::SavedTrayCloakBaseline>,
    pub(in crate::explorer_guard) registered_appbars: Vec<isize>,
    pub(in crate::explorer_guard) original_workarea: Option<RECT>,
    pub(in crate::explorer_guard) original_monitor_workareas: HashMap<isize, RECT>,
    pub(in crate::explorer_guard) original_monitor_rects: HashMap<isize, RECT>,
    pub(in crate::explorer_guard) workarea_modified: bool,
    pub(in crate::explorer_guard) original_tray_state: Option<usize>,
    pub(in crate::explorer_guard) tray_state_modified: bool,
}

pub(in crate::explorer_guard) static RESTORE_REGISTRY: OnceLock<Mutex<RestoreRegistry>> =
    OnceLock::new();
pub(in crate::explorer_guard) static HOOKS_INSTALLED: Once = Once::new();
pub(in crate::explorer_guard) static HID_SHELL_WINDOWS: AtomicBool = AtomicBool::new(false);
pub(super) static WORKAREA_UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub(crate) struct WorkAreaReentrancyGuard;

impl WorkAreaReentrancyGuard {
    pub(crate) fn try_enter() -> Option<Self> {
        (!WORKAREA_UPDATE_IN_PROGRESS.swap(true, Ordering::AcqRel)).then_some(Self)
    }
}

impl Drop for WorkAreaReentrancyGuard {
    fn drop(&mut self) {
        WORKAREA_UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    }
}

/// Returns `true` while `enforce_primary_workarea` is actively calling `SPI_SETWORKAREA` so
/// re-entrant `WM_SETTINGCHANGE` callbacks cannot trigger a self-excitation loop.
pub fn is_workarea_update_in_progress() -> bool {
    WORKAREA_UPDATE_IN_PROGRESS.load(Ordering::Acquire)
}

pub(in crate::explorer_guard) fn registry() -> &'static Mutex<RestoreRegistry> {
    RESTORE_REGISTRY.get_or_init(|| Mutex::new(RestoreRegistry::default()))
}

pub(in crate::explorer_guard) fn push_unique(vec: &mut Vec<isize>, hwnd: isize) {
    if hwnd != 0 && !vec.contains(&hwnd) {
        vec.push(hwnd);
    }
}

/// Returns `true` if `ExplorerGuard` currently has native taskbar windows (`Shell_TrayWnd`) hidden.
pub(crate) fn are_shell_taskbars_hidden() -> bool {
    HID_SHELL_WINDOWS.load(Ordering::Acquire)
}

/// Marks system work areas as modified so `restore_original_workarea` and `emergency_restore_all`
/// ALWAYS restore every display's original `rcWork` (even if `ABM_SETPOS` ran before
/// `SPI_SETWORKAREA`).
pub(crate) fn mark_workarea_modified() {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.workarea_modified = true;
}

/// Records an HWND that has been hidden so [`super::emergency_restore_all`] will restore it.
pub(crate) fn register_hidden_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    push_unique(&mut reg.hidden_hwnds, hwnd);
}

/// Removes an HWND from the hidden restoration list (e.g. after clean restoration).
pub(crate) fn unregister_hidden_hwnd(hwnd: isize) {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.hidden_hwnds.retain(|&h| h != hwnd);
}

/// Registers an AppBar HWND in the global emergency restoration registry so
/// panic / Ctrl+C / escape hotkey will ALWAYS call `SHAppBarMessage(ABM_REMOVE)`.
pub fn register_appbar_hwnd(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    push_unique(&mut reg.registered_appbars, hwnd);
}

/// Removes an AppBar HWND from the global emergency restoration registry after clean `ABM_REMOVE`.
pub fn unregister_appbar_hwnd(hwnd: isize) {
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.registered_appbars.retain(|&h| h != hwnd);
}

const MAX_EXTRA_EMERGENCY_RESTORE_HOOKS: usize = 16;
pub(in crate::explorer_guard) static EXTRA_EMERGENCY_RESTORE_HOOKS: [AtomicUsize;
    MAX_EXTRA_EMERGENCY_RESTORE_HOOKS] =
    [const { AtomicUsize::new(0) }; MAX_EXTRA_EMERGENCY_RESTORE_HOOKS];
static EXTRA_RESTORE_ACTIVE_TID: AtomicU32 = AtomicU32::new(0);

/// Registers an idempotent process-global restoration hook invoked by [`super::emergency_restore_all`].
///
/// Used by higher-level crates such as `shell-app`'s WPN native toast suppression
/// (`os_services::wpn::suppress::restore_from_backup`) so all four fail-safe restoration paths
/// (panic hook, console Ctrl+C/close/logoff/shutdown handler, RAII drop, and `Ctrl+Alt+Shift+Q`)
/// unconditionally restore external OS state.
///
/// Note: `shell-launcher` (planned under `replace-explorer-shell`, currently frozen) will also
/// invoke this restoration path / WPN backup restoration before falling back to `explorer.exe`.
///
/// Lock-free and deduplicated by function pointer address. Returns `true` if registered (newly
/// inserted or already present), or `false` if the hook table is full.
pub fn register_extra_emergency_restore_hook(hook: fn()) -> bool {
    let addr = hook as usize;
    if addr == 0 {
        return false;
    }
    for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
        let cur = slot.load(Ordering::Acquire);
        if cur == addr {
            return true;
        }
        if cur == 0
            && slot
                .compare_exchange(0, addr, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return true;
        }
        if slot.load(Ordering::Acquire) == addr {
            return true;
        }
    }
    false
}

pub(in crate::explorer_guard) fn run_extra_emergency_restore_hooks() {
    let tid = unsafe { GetCurrentThreadId() };
    if tid != 0 && EXTRA_RESTORE_ACTIVE_TID.load(Ordering::Acquire) == tid {
        return;
    }
    let claimed_tid = tid != 0
        && EXTRA_RESTORE_ACTIVE_TID
            .compare_exchange(0, tid, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
    struct TidReset(bool, u32);
    impl Drop for TidReset {
        fn drop(&mut self) {
            if self.0 {
                let _ = EXTRA_RESTORE_ACTIVE_TID.compare_exchange(
                    self.1,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }
    }
    let _reset = TidReset(claimed_tid, tid);

    for slot in &EXTRA_EMERGENCY_RESTORE_HOOKS {
        let addr = slot.load(Ordering::Acquire);
        if addr == 0 {
            continue;
        }
        // SAFETY: Every non-zero slot value was stored by `register_extra_emergency_restore_hook`
        // from a valid `fn()` pointer.
        let hook: fn() = unsafe { std::mem::transmute::<usize, fn()>(addr) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(hook));
    }
}
