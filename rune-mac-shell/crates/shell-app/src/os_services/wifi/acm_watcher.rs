//! Event-driven Native Wifi ACM notification watcher (`WlanRegisterNotification`).

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::NetworkManagement::WiFi::{
    L2_NOTIFICATION_DATA, WLAN_CONNECTION_NOTIFICATION_DATA, WLAN_NOTIFICATION_SOURCE_ACM,
    WLAN_NOTIFICATION_SOURCE_NONE, WlanRegisterNotification,
    wlan_notification_acm_connection_complete, wlan_notification_acm_disconnected,
    wlan_notification_acm_interface_arrival, wlan_notification_acm_interface_removal,
    wlan_notification_acm_scan_complete, wlan_notification_acm_scan_fail,
};

use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::submit_mta;
use super::client::{WlanClientHandle, utf16_slice_to_string};
use super::connect::{forget_wifi_profile, format_wlan_reason, pending_new_profile_slot};
use super::types::WifiAcmEvent;

struct WifiAcmCallbackCtx {
    stopped: Arc<AtomicBool>,
    emit: Arc<dyn Fn(WifiAcmEvent) + Send + Sync>,
}

unsafe extern "system" fn wlan_acm_notification_cb(
    data: *mut L2_NOTIFICATION_DATA,
    context: *mut c_void,
) {
    if data.is_null() || context.is_null() || is_process_shutting_down() {
        return;
    }
    let ctx = unsafe { &*(context as *const WifiAcmCallbackCtx) };
    if ctx.stopped.load(Ordering::Acquire) {
        return;
    }
    let notif = unsafe { &*data };
    if notif.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
        return;
    }

    let code = notif.NotificationCode as i32;
    let emit = Arc::clone(&ctx.emit);
    let stopped = Arc::clone(&ctx.stopped);

    if code == wlan_notification_acm_connection_complete.0
        && !notif.pData.is_null()
        && (notif.dwDataSize as usize) >= size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
    {
        let conn = unsafe { &*(notif.pData as *const WLAN_CONNECTION_NOTIFICATION_DATA) };
        let reason_code = conn.wlanReasonCode;
        let profile_name = utf16_slice_to_string(&conn.strProfileName);

        // Dispatch onto MTA pool so we never call `WlanDeleteProfile` inside the WLAN RPC callback.
        submit_mta(move || {
            if stopped.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let matched_pending = {
                let mut guard = pending_new_profile_slot()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if guard
                    .as_ref()
                    .is_some_and(|p| p.profile_name == profile_name)
                {
                    guard.take().is_some()
                } else {
                    false
                }
            };

            if reason_code == 0 {
                (emit)(WifiAcmEvent::ConnectionSucceeded { profile_name });
            } else {
                let deleted = if matched_pending {
                    forget_wifi_profile(&profile_name)
                } else {
                    false
                };
                let reason_text = format_wlan_reason(reason_code);
                let message = if deleted {
                    format!("连接“{profile_name}”失败（密码可能不正确）：{reason_text}")
                } else {
                    format!("连接“{profile_name}”失败：{reason_text}")
                };
                (emit)(WifiAcmEvent::ConnectionFailed {
                    profile_name,
                    reason_code,
                    message,
                    deleted_new_profile: deleted,
                });
            }
        });
        return;
    }

    let simple_evt = if code == wlan_notification_acm_scan_complete.0 {
        Some(WifiAcmEvent::ScanComplete)
    } else if code == wlan_notification_acm_scan_fail.0 {
        Some(WifiAcmEvent::ScanFailed)
    } else if code == wlan_notification_acm_disconnected.0 {
        Some(WifiAcmEvent::Disconnected)
    } else if code == wlan_notification_acm_interface_arrival.0
        || code == wlan_notification_acm_interface_removal.0
    {
        Some(WifiAcmEvent::InterfaceChanged)
    } else {
        None
    };

    if let Some(ev) = simple_evt {
        submit_mta(move || {
            if !stopped.load(Ordering::Acquire) && !is_process_shutting_down() {
                (emit)(ev);
            }
        });
    }
}

/// RAII watcher subscribed to `WlanRegisterNotification(WLAN_NOTIFICATION_SOURCE_ACM)`.
///
/// Unregisters and closes its dedicated `WlanOpenHandle` cleanly on drop without blocking UI.
pub struct WifiAcmWatcher {
    stopped: Arc<AtomicBool>,
    state: Arc<Mutex<Option<(WlanClientHandle, usize)>>>,
}

impl WifiAcmWatcher {
    pub fn start(emit: Arc<dyn Fn(WifiAcmEvent) + Send + Sync>) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let state: Arc<Mutex<Option<(WlanClientHandle, usize)>>> = Arc::new(Mutex::new(None));

        let stopped_c = Arc::clone(&stopped);
        let state_c = Arc::clone(&state);
        submit_mta(move || {
            if stopped_c.load(Ordering::Acquire) || is_process_shutting_down() {
                return;
            }
            let Some(handle) = WlanClientHandle::open() else {
                return;
            };
            let ctx_box = Box::new(WifiAcmCallbackCtx {
                stopped: Arc::clone(&stopped_c),
                emit,
            });
            let ctx_ptr = Box::into_raw(ctx_box);
            let mut prev_source = 0u32;
            let rc = unsafe {
                WlanRegisterNotification(
                    handle.raw(),
                    WLAN_NOTIFICATION_SOURCE_ACM,
                    false,
                    Some(wlan_acm_notification_cb),
                    Some(ctx_ptr.cast::<c_void>()),
                    None,
                    Some(&mut prev_source),
                )
            };
            if rc != ERROR_SUCCESS.0 {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                return;
            }

            let abandoned = {
                let mut guard = state_c.lock().unwrap_or_else(|e| e.into_inner());
                if stopped_c.load(Ordering::Acquire) {
                    Some((handle, ctx_ptr as usize))
                } else {
                    *guard = Some((handle, ctx_ptr as usize));
                    None
                }
            };
            if let Some((stale_h, stale_ctx)) = abandoned {
                unregister_acm_watcher(stale_h, stale_ctx);
            }
        });

        Self { stopped, state }
    }
}

fn unregister_acm_watcher(handle: WlanClientHandle, ctx_addr: usize) {
    if !is_process_shutting_down() {
        let mut prev_source = 0u32;
        unsafe {
            let _ = WlanRegisterNotification(
                handle.raw(),
                WLAN_NOTIFICATION_SOURCE_NONE,
                false,
                None,
                None,
                None,
                Some(&mut prev_source),
            );
        }
    }
    drop(handle);
    if ctx_addr != 0 && !is_process_shutting_down() {
        unsafe {
            drop(Box::from_raw(ctx_addr as *mut WifiAcmCallbackCtx));
        }
    }
}

impl Drop for WifiAcmWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let state = Arc::clone(&self.state);
        submit_mta(move || {
            let taken = state.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((handle, ctx_addr)) = taken {
                unregister_acm_watcher(handle, ctx_addr);
            }
        });
    }
}
