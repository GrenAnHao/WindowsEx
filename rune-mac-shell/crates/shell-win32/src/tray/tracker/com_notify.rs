use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, HWND, S_OK};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface};

use super::super::state::TrayState;
use super::super::types::{
    CLSID_TRAY_NOTIFY, IID_INOTIFICATION_CB, IID_ITRAY_NOTIFY_LEGACY, IID_ITRAY_NOTIFY_WIN8PLUS,
    IID_IUNKNOWN,
};

/// Binary layout of Explorer's `NOTIFYITEM` passed to `INotificationCb::Notify`.
#[repr(C)]
pub struct NotifyItem {
    pub psz_exe_name: *mut u16,
    pub psz_tip: *mut u16,
    pub h_icon: HICON,
    pub h_wnd: HWND,
    pub dw_preference: u32,
    pub u_id: u32,
    pub guid_item: GUID,
}

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(this: *mut c_void, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(this: *mut c_void) -> u32,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
struct ITrayNotifyWin8Vtbl {
    base: IUnknownVtbl,
    register_callback: unsafe extern "system" fn(
        this: *mut c_void,
        callback: *mut c_void,
        cookie: *mut u32,
    ) -> HRESULT,
    unregister_callback: unsafe extern "system" fn(this: *mut c_void, cookie: *const u32) -> HRESULT,
    set_preference: unsafe extern "system" fn(this: *mut c_void, item: *const NotifyItem) -> HRESULT,
    enable_auto_tray: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
    do_action: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
}

#[repr(C)]
struct ITrayNotifyLegacyVtbl {
    base: IUnknownVtbl,
    register_callback:
        unsafe extern "system" fn(this: *mut c_void, callback: *mut c_void) -> HRESULT,
    set_preference: unsafe extern "system" fn(this: *mut c_void, item: *const NotifyItem) -> HRESULT,
    enable_auto_tray: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
}

#[repr(C)]
pub(in crate::tray) struct INotificationCbVtbl {
    base: IUnknownVtbl,
    notify: unsafe extern "system" fn(
        this: *mut c_void,
        dw_message: u32,
        notify_item: *mut NotifyItem,
    ) -> HRESULT,
}

#[repr(C)]
pub(in crate::tray) struct NotificationCbObject {
    pub(in crate::tray) vtable: &'static INotificationCbVtbl,
    pub(in crate::tray) ref_count: AtomicU32,
    pub(in crate::tray) state: Arc<Mutex<TrayState>>,
}

pub(in crate::tray) static NOTIFICATION_CB_VTBL: INotificationCbVtbl = INotificationCbVtbl {
    base: IUnknownVtbl {
        query_interface: cb_query_interface,
        add_ref: cb_add_ref,
        release: cb_release,
    },
    notify: cb_notify,
};

unsafe extern "system" fn cb_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    let guid = unsafe { *riid };
    if guid == IID_IUNKNOWN || guid == IID_INOTIFICATION_CB {
        unsafe {
            *ppv = this;
            cb_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const NotificationCbObject) };
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

pub(in crate::tray) unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const NotificationCbObject) };
    let prev = obj.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut NotificationCbObject));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn cb_notify(
    this: *mut c_void,
    dw_message: u32,
    notify_item: *mut NotifyItem,
) -> HRESULT {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if this.is_null() || notify_item.is_null() {
            return;
        }
        let obj = unsafe { &*(this as *const NotificationCbObject) };
        let item = unsafe { &*notify_item };
        let pending = {
            if let Ok(mut guard) = obj.state.lock() {
                guard
                    .upsert_from_notify(dw_message, item)
                    .map(|list| (Arc::clone(&guard.on_change), list))
            } else {
                None
            }
        };
        if let Some((cb, list)) = pending {
            for entry in &list {
                crate::logger::log_info(format!(
                    "tray icon discovered: exe='{}' tooltip='{}' hwnd=0x{:x} uid={} cb=0x{:x} ver={} visible={} promoted={}",
                    entry.exe_name,
                    entry.tooltip,
                    entry.hwnd,
                    entry.uid,
                    entry.callback_message,
                    entry.version,
                    entry.is_visible,
                    entry.is_promoted
                ));
            }
            crate::logger::log_info(format!("tray refresh committed {} icons", list.len()));
            super::watchers::publish_tracker_snapshot(cb, list);
        }
    }));
    S_OK
}

pub(in crate::tray) enum TrayNotifyConnection {
    Win8Plus { ptr: *mut c_void, cookie: u32 },
    Legacy { ptr: *mut c_void },
}

impl TrayNotifyConnection {
    pub(in crate::tray) unsafe fn try_connect(cb_ptr: *mut c_void) -> Option<Self> {
        let unknown: IUnknown =
            unsafe { CoCreateInstance(&CLSID_TRAY_NOTIFY, None, CLSCTX_LOCAL_SERVER) }.ok()?;

        let mut raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { unknown.query(&IID_ITRAY_NOTIFY_WIN8PLUS, &mut raw) };
        if hr.is_ok() && !raw.is_null() {
            let vtbl = unsafe { *(raw as *const *const ITrayNotifyWin8Vtbl) };
            let mut cookie: u32 = 0;
            let reg_hr = unsafe { ((*vtbl).register_callback)(raw, cb_ptr, &mut cookie) };
            if reg_hr.is_ok() && cookie != 0 {
                return Some(Self::Win8Plus { ptr: raw, cookie });
            }
            let stub_cookie_zero = reg_hr.is_ok() && cookie == 0;
            unsafe {
                ((*vtbl).base.release)(raw);
            }
            if stub_cookie_zero {
                crate::logger::log_info(
                    "ITrayNotifyWin8 RegisterCallback returned stub cookie=0; disabling COM mode",
                );
                return None;
            }
        }

        let mut raw_legacy: *mut c_void = std::ptr::null_mut();
        let hr_legacy = unsafe { unknown.query(&IID_ITRAY_NOTIFY_LEGACY, &mut raw_legacy) };
        if hr_legacy.is_ok() && !raw_legacy.is_null() {
            let vtbl = unsafe { *(raw_legacy as *const *const ITrayNotifyLegacyVtbl) };
            let reg_hr = unsafe { ((*vtbl).register_callback)(raw_legacy, cb_ptr) };
            if reg_hr.is_ok() {
                return Some(Self::Legacy { ptr: raw_legacy });
            }
            unsafe {
                ((*vtbl).base.release)(raw_legacy);
            }
        }

        None
    }

    pub(in crate::tray) unsafe fn disconnect(self) {
        match self {
            Self::Win8Plus { ptr, cookie } => unsafe {
                let vtbl = *(ptr as *const *const ITrayNotifyWin8Vtbl);
                let _ = ((*vtbl).unregister_callback)(ptr, &cookie);
                ((*vtbl).base.release)(ptr);
            },
            Self::Legacy { ptr } => unsafe {
                let vtbl = *(ptr as *const *const ITrayNotifyLegacyVtbl);
                let _ = ((*vtbl).register_callback)(ptr, std::ptr::null_mut());
                ((*vtbl).base.release)(ptr);
            },
        }
    }
}
