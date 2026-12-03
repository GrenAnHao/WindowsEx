//! WNF subscription for `WNF_WPN_USER_PLATFORM_READY` via `windows_link::link!("ntdll.dll" ...)`
//! (Design D2 / Task 2.3).
//!
//! # Win11 26200 Hardening
//! - Queries `NtQueryWnfStateData` first to capture the current `change_stamp` so initial
//!   subscription never misfires on the already-ready platform state.
//! - Strictly validates the callback payload (`length >= 4 && ready_u32 != 0`) so service-stop
//!   notifications carrying `0` are ignored and reconnect only runs when `WpnUserService` reports
//!   platform-ready (`!= 0`).
//! - `Drop` clears the callback under lock, invokes `RtlUnsubscribeWnfNotificationWaitForCompletion`
//!   (unless `RtlDllShutdownInProgress`), and only then reclaims the context `Arc`.

use std::ffi::c_void;
use std::ptr;
use std::sync::{Arc, Mutex};

use super::super::raii_handles::is_process_shutting_down;

/// `WNF_WPN_USER_PLATFORM_READY` — signaled by `WpnUserService` when the user notification
/// platform transitions to stopping (`0`) or ready (`1`).
pub const WNF_WPN_USER_PLATFORM_READY: u64 = 0x4188_1E3A_A3BC_08F5;

type WnfUserCallback = unsafe extern "system" fn(
    state_name: u64,
    change_stamp: u32,
    type_id: *const c_void,
    context: *mut c_void,
    buffer: *const c_void,
    length: u32,
) -> i32;

windows_link::link!(
    "ntdll.dll" "system" fn NtQueryWnfStateData(
        state_name: *const u64,
        type_id: *const c_void,
        explicit_scope: *const c_void,
        change_stamp: *mut u32,
        buffer: *mut c_void,
        length: *mut u32
    ) -> i32
);

windows_link::link!(
    "ntdll.dll" "system" fn RtlSubscribeWnfStateChangeNotification(
        subscription: *mut *mut c_void,
        state_name: u64,
        change_stamp: u32,
        callback: WnfUserCallback,
        callback_context: *mut c_void,
        type_id: *const c_void,
        serialization_group: u32,
        unknown: u32
    ) -> i32
);

windows_link::link!(
    "ntdll.dll" "system" fn RtlUnsubscribeWnfNotificationWaitForCompletion(
        subscription: *mut c_void
    ) -> i32
);

/// Pure-Rust payload validator for `WNF_WPN_USER_PLATFORM_READY`.
///
/// Returns `true` strictly when the payload contains at least 4 bytes and its leading native-endian
/// `u32` is non-zero (`!= 0`), filtering out service-stopping (`0`) and malformed/empty payloads.
#[inline]
pub fn is_platform_ready_payload(payload: &[u8]) -> bool {
    if payload.len() < 4 {
        return false;
    }
    let ready_u32 = u32::from_ne_bytes([payload[0], payload[1], payload[2], payload[3]]);
    ready_u32 != 0
}

unsafe fn is_platform_ready_raw(buffer: *const c_void, length: u32) -> bool {
    if buffer.is_null() || length < 4 {
        return false;
    }
    // SAFETY: Caller (`ntdll`) guarantees `buffer` is valid for `length` bytes (`>= 4`).
    let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), 4) };
    is_platform_ready_payload(bytes)
}

/// Snapshot returned by [`query_platform_ready`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WnfPlatformState {
    pub change_stamp: u32,
    pub ready_value: u32,
    pub is_ready: bool,
}

/// Queries the current `WNF_WPN_USER_PLATFORM_READY` state & `change_stamp`.
pub fn query_platform_ready() -> Result<WnfPlatformState, i32> {
    let state_name = WNF_WPN_USER_PLATFORM_READY;
    let mut change_stamp: u32 = 0;
    let mut value: u32 = 0;
    let mut length: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        NtQueryWnfStateData(
            &state_name,
            ptr::null(),
            ptr::null(),
            &mut change_stamp,
            (&mut value as *mut u32).cast::<c_void>(),
            &mut length,
        )
    };
    if status < 0 {
        return Err(status);
    }
    let is_ready = length >= 4 && value != 0;
    Ok(WnfPlatformState {
        change_stamp,
        ready_value: if length >= 4 { value } else { 0 },
        is_ready,
    })
}

struct WnfContext {
    on_ready: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

unsafe extern "system" fn wnf_ready_cb(
    _state_name: u64,
    _change_stamp: u32,
    _type_id: *const c_void,
    context: *mut c_void,
    buffer: *const c_void,
    length: u32,
) -> i32 {
    if context.is_null() || !unsafe { is_platform_ready_raw(buffer, length) } {
        return 0;
    }
    // SAFETY: `context` points to a live `Arc<WnfContext>` kept alive until
    // `RtlUnsubscribeWnfNotificationWaitForCompletion` completes in `WnfSubscription::drop`.
    let ctx = unsafe { &*(context as *const WnfContext) };
    if let Ok(guard) = ctx.on_ready.lock()
        && let Some(cb) = guard.as_ref()
    {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(cb));
    }
    0
}

/// RAII handle for an active `WNF_WPN_USER_PLATFORM_READY` subscription.
///
/// Dropping this handle deterministically waits for all in-flight WNF callbacks to finish via
/// `RtlUnsubscribeWnfNotificationWaitForCompletion` before freeing callback state.
pub struct WnfSubscription {
    subscription: *mut c_void,
    ctx: *const WnfContext,
}

// SAFETY: WNF subscription handles are process-wide ntdll tokens safe to unsubscribe from any
// thread, and `WnfContext` is synchronized via `Mutex`.
unsafe impl Send for WnfSubscription {}

impl WnfSubscription {
    /// Subscribes to `WNF_WPN_USER_PLATFORM_READY`, capturing the initial `change_stamp` first so
    /// the current platform state does not spuriously fire `on_ready`.
    ///
    /// `on_ready` is invoked strictly when a future notification arrives with
    /// `length >= 4 && ready_u32 != 0`.
    pub fn subscribe_platform_ready(
        on_ready: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, i32> {
        let initial_stamp = query_platform_ready().map(|s| s.change_stamp).unwrap_or(0);
        let ctx = Arc::into_raw(Arc::new(WnfContext {
            on_ready: Mutex::new(Some(Box::new(on_ready))),
        }));
        let mut subscription: *mut c_void = ptr::null_mut();
        let status = unsafe {
            RtlSubscribeWnfStateChangeNotification(
                &mut subscription,
                WNF_WPN_USER_PLATFORM_READY,
                initial_stamp,
                wnf_ready_cb,
                ctx as *mut c_void,
                ptr::null(),
                0,
                0,
            )
        };
        if status == 0 && !subscription.is_null() {
            Ok(Self { subscription, ctx })
        } else {
            // SAFETY: Subscription failed so ntdll holds no reference to `ctx`.
            unsafe {
                drop(Arc::from_raw(ctx));
            }
            Err(if status != 0 { status } else { -1 })
        }
    }

    /// Explicitly unsubscribes and waits for completion.
    pub fn unsubscribe(mut self) {
        self.unsubscribe_inner();
    }

    fn unsubscribe_inner(&mut self) {
        if self.subscription.is_null() {
            return;
        }
        let sub = std::mem::replace(&mut self.subscription, ptr::null_mut());
        let ctx = std::mem::replace(&mut self.ctx, ptr::null());
        if !ctx.is_null() {
            // SAFETY: `ctx` remains valid until after `RtlUnsubscribeWnfNotificationWaitForCompletion`.
            let ctx_ref = unsafe { &*ctx };
            if let Ok(mut guard) = ctx_ref.on_ready.lock() {
                *guard = None;
            }
        }
        if !is_process_shutting_down() {
            unsafe {
                let _ = RtlUnsubscribeWnfNotificationWaitForCompletion(sub);
                if !ctx.is_null() {
                    drop(Arc::from_raw(ctx));
                }
            }
        }
    }
}

impl Drop for WnfSubscription {
    fn drop(&mut self) {
        self.unsubscribe_inner();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    #[test]
    fn platform_ready_payload_validation_rejects_short_and_zero_and_accepts_nonzero() {
        assert!(!is_platform_ready_payload(&[]));
        assert!(!is_platform_ready_payload(&[1]));
        assert!(!is_platform_ready_payload(&[1, 0, 0]));
        assert!(!is_platform_ready_payload(&0u32.to_ne_bytes()));
        assert!(!is_platform_ready_payload(&[0, 0, 0, 0, 1, 1]));

        assert!(is_platform_ready_payload(&1u32.to_ne_bytes()));
        assert!(is_platform_ready_payload(&2u32.to_ne_bytes()));
        assert!(is_platform_ready_payload(&[1, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn wnf_initial_subscription_captures_change_stamp_without_spurious_trigger() {
        // Live Windows 11 query must not fail or panic.
        let state = query_platform_ready().expect("NtQueryWnfStateData(WNF_WPN_USER_PLATFORM_READY)");
        let _ = (state.change_stamp, state.ready_value, state.is_ready);

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let sub = WnfSubscription::subscribe_platform_ready(move || {
            hits_cb.fetch_add(1, Ordering::AcqRel);
        })
        .expect("subscribe WNF_WPN_USER_PLATFORM_READY");

        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            hits.load(Ordering::Acquire),
            0,
            "initial WNF subscription must not misfire on pre-existing change_stamp"
        );
        sub.unsubscribe();
    }
}
