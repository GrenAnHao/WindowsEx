//! [`FocusDismissSubclass`] (`WM_ACTIVATE` -> `WA_INACTIVE`) guard for focus-bearing overlays.

use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, PostMessageW, WA_INACTIVE, WM_ACTIVATE, WM_DPICHANGED, WM_MOVE, WM_NCDESTROY,
    WM_PAINT, WM_SIZE, WM_WINDOWPOSCHANGED,
};

use crate::hit_test::{is_repositioning_hwnd, validate_and_complete_paint};
use crate::window_style::{subclass_detach_msg, validate_hwnd};
use crate::{CompositorError, Result};

/// Unique monotonically increasing subclass ID generator (`"SHFD"` base) for [`FocusDismissSubclass`].
static NEXT_FOCUS_SUBCLASS_ID: AtomicUsize = AtomicUsize::new(0x5348_4644);

struct FocusDismissState {
    on_dismiss: Arc<dyn Fn() + Send + Sync>,
    enabled: AtomicBool,
    detached: AtomicBool,
}

/// RAII guard for a `comctl32` `SetWindowSubclass` that invokes `on_dismiss` whenever its window
/// loses activation (`WM_ACTIVATE` with `(wParam & 0xFFFF) == WA_INACTIVE`).
///
/// Reclaims its callback `Arc` exactly once across `WM_NCDESTROY` and `Drop`.
pub struct FocusDismissSubclass {
    hwnd: HWND,
    owner_tid: u32,
    subclass_id: usize,
    state: Arc<FocusDismissState>,
    raw_ref_ptr: *const FocusDismissState,
}

// SAFETY: `FocusDismissSubclass` holds an opaque `HWND`, numeric ID, and `Arc<FocusDismissState>`.
unsafe impl Send for FocusDismissSubclass {}

impl FocusDismissSubclass {
    /// Installs the `WM_ACTIVATE` focus-loss dismiss subclass on `hwnd`.
    pub fn install(hwnd: isize, on_dismiss: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let hwnd_win = validate_hwnd(hwnd)?;
        let subclass_id = NEXT_FOCUS_SUBCLASS_ID.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(FocusDismissState {
            on_dismiss,
            enabled: AtomicBool::new(true),
            detached: AtomicBool::new(false),
        });
        let raw_ref_ptr = Arc::into_raw(Arc::clone(&state));

        // SAFETY: `hwnd_win` is a live window and `raw_ref_ptr` stays alive until either
        // `WM_NCDESTROY` or `Drop` calls `RemoveWindowSubclass` and reclaims the `Arc`.
        let installed = unsafe {
            SetWindowSubclass(
                hwnd_win,
                Some(focus_dismiss_proc),
                subclass_id,
                raw_ref_ptr as usize,
            )
            .as_bool()
        };

        if !installed {
            // SAFETY: `SetWindowSubclass` failed so `focus_dismiss_proc` will never observe `raw_ref_ptr`.
            unsafe {
                drop(Arc::from_raw(raw_ref_ptr));
            }
            return Err(CompositorError::win32(
                "SetWindowSubclass(FocusDismissSubclass)",
                format!("failed to install focus-dismiss subclass on HWND 0x{hwnd:x}"),
            ));
        }

        Ok(Self {
            hwnd: hwnd_win,
            owner_tid: unsafe { GetCurrentThreadId() },
            subclass_id,
            state,
            raw_ref_ptr,
        })
    }

    /// Enables or pauses `WA_INACTIVE` dismissal callbacks without removing the subclass.
    pub fn set_enabled(&self, enabled: bool) {
        self.state.enabled.store(enabled, Ordering::Release);
    }

    /// Returns `true` if `WA_INACTIVE` dismissal callbacks are currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.state.enabled.load(Ordering::Acquire)
    }

    /// Returns the raw `HWND` as `isize`.
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for FocusDismissSubclass {
    fn drop(&mut self) {
        self.state.enabled.store(false, Ordering::Release);
        if self.state.detached.load(Ordering::Acquire) {
            return;
        }
        let cur_tid = unsafe { GetCurrentThreadId() };
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        if alive && cur_tid != self.owner_tid {
            let detach_msg = subclass_detach_msg();
            if detach_msg != 0
                && unsafe {
                    PostMessageW(
                        Some(self.hwnd),
                        detach_msg,
                        WPARAM(self.subclass_id),
                        LPARAM(0),
                    )
                }
                .is_ok()
            {
                return;
            }
            if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
                return;
            }
        }
        let removed = if alive {
            unsafe {
                RemoveWindowSubclass(self.hwnd, Some(focus_dismiss_proc), self.subclass_id)
                    .as_bool()
            }
        } else {
            true
        };

        if removed && !self.state.detached.swap(true, Ordering::AcqRel) {
            unsafe {
                drop(Arc::from_raw(self.raw_ref_ptr));
            }
        }
    }
}

unsafe extern "system" fn focus_dismiss_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    catch_unwind(AssertUnwindSafe(|| {
        let _keepalive = (dw_ref_data != 0).then(|| {
            let borrowed = ManuallyDrop::new(unsafe {
                Arc::from_raw(dw_ref_data as *const FocusDismissState)
            });
            Arc::clone(&borrowed)
        });
        let detach_msg = subclass_detach_msg();
        if detach_msg != 0 && umsg == detach_msg && wparam.0 == uid_subclass {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(focus_dismiss_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const FocusDismissState;
                if !unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) } {
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            return LRESULT(0);
        }
        unsafe {
            focus_dismiss_proc_inner(hwnd, umsg, wparam, lparam, uid_subclass, dw_ref_data)
        }
    }))
    .unwrap_or(LRESULT(0))
}

unsafe fn focus_dismiss_proc_inner(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    dw_ref_data: usize,
) -> LRESULT {
    match umsg {
        WM_PAINT if is_repositioning_hwnd(hwnd.0 as isize) => {
            validate_and_complete_paint(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED | WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE
            if is_repositioning_hwnd(hwnd.0 as isize) =>
        {
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let callback = if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE
                && dw_ref_data != 0
                && !is_repositioning_hwnd(hwnd.0 as isize)
            {
                // SAFETY: `dw_ref_data` is a live `Arc::into_raw` pointer owned by this subclass.
                let state = unsafe { &*(dw_ref_data as *const FocusDismissState) };
                if state.enabled.load(Ordering::Acquire) {
                    Some(Arc::clone(&state.on_dismiss))
                } else {
                    None
                }
            } else {
                None
            };
            // SAFETY: Forward `WM_ACTIVATE` before invoking user callback so Win32 deactivation
            // finishes cleanly even if the callback hides or destroys the window.
            let result = unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) };
            if let Some(on_dismiss) = callback {
                on_dismiss();
            }
            result
        }
        WM_NCDESTROY => {
            // SAFETY: Uninstall subclass cleanly before HWND destruction completes.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(focus_dismiss_proc), uid_subclass);
            }
            if dw_ref_data != 0 {
                let state_ptr = dw_ref_data as *const FocusDismissState;
                // SAFETY: `state_ptr` was produced by `Arc::into_raw` in `install`.
                let already_detached =
                    unsafe { (*state_ptr).detached.swap(true, Ordering::AcqRel) };
                if !already_detached {
                    // SAFETY: `detached` transitioned `false -> true` exactly once.
                    unsafe {
                        drop(Arc::from_raw(state_ptr));
                    }
                }
            }
            // SAFETY: Forward `WM_NCDESTROY` down the subclass chain.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
        _ => {
            // SAFETY: Forward all other messages untouched.
            unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
        }
    }
}
