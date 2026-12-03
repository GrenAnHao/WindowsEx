//! Windows Power Overlay Mode ("Best Power Efficiency" / Energy Saver) via runtime
//! `GetProcAddress` lookup on `powrprof.dll`.
//!
//! Switches cleanly between:
//! - Best Power Efficiency overlay GUID `{961cc777-2547-4f9d-8174-7d86181b8a7a}`
//! - Balanced overlay GUID `GUID::zeroed()`
//!
//! Also inspects `GetSystemPowerStatus().SystemStatusFlag == 1` so battery saver status is
//! reflected accurately. Degrades gracefully to `None` when the OS does not export the overlay
//! APIs (zero panics).

use std::sync::OnceLock;

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::GUID;

use super::raii_handles::OwnedLibrary;
use super::thread_pool::submit_mta;

/// Windows "Best Power Efficiency" power mode overlay scheme GUID.
pub const POWER_OVERLAY_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
/// Windows "Balanced" default power mode overlay scheme GUID (all zeroes).
pub const POWER_OVERLAY_BALANCED: GUID = GUID::zeroed();

type PowerGetActualOverlaySchemeFn = unsafe extern "system" fn(*mut GUID) -> u32;
type PowerSetActiveOverlaySchemeFn = unsafe extern "system" fn(GUID) -> u32;

struct PowrprofOverlayApi {
    _lib: OwnedLibrary,
    get_actual: Option<PowerGetActualOverlaySchemeFn>,
    set_active: Option<PowerSetActiveOverlaySchemeFn>,
}

static POWRPROF_OVERLAY_API: OnceLock<Option<PowrprofOverlayApi>> = OnceLock::new();

fn powrprof_api() -> Option<&'static PowrprofOverlayApi> {
    POWRPROF_OVERLAY_API
        .get_or_init(|| {
            let lib = OwnedLibrary::load("powrprof.dll")?;
            let get_actual = lib
                .proc_address(c"PowerGetActualOverlayScheme")
                .map(|p| unsafe {
                    std::mem::transmute::<*const std::ffi::c_void, PowerGetActualOverlaySchemeFn>(p)
                });
            let set_active = lib
                .proc_address(c"PowerSetActiveOverlayScheme")
                .map(|p| unsafe {
                    std::mem::transmute::<*const std::ffi::c_void, PowerSetActiveOverlaySchemeFn>(p)
                });
            Some(PowrprofOverlayApi {
                _lib: lib,
                get_actual,
                set_active,
            })
        })
        .as_ref()
}

/// Queries the active Windows Power Overlay scheme GUID via `powrprof!PowerGetActualOverlayScheme`.
pub fn read_active_overlay_scheme() -> Option<GUID> {
    let get_fn = powrprof_api()?.get_actual?;
    let mut guid = POWER_OVERLAY_BALANCED;
    let rc = unsafe { get_fn(&mut guid) };
    (rc == 0).then_some(guid)
}

/// Reads whether Energy Saver / Best Power Efficiency mode is currently active (`Some(bool)`),
/// or `None` if power overlay APIs are unavailable on this Windows build.
pub fn read_energy_saver_enabled() -> Option<bool> {
    let api = powrprof_api()?;
    if api.get_actual.is_none() && api.set_active.is_none() {
        return None;
    }
    let overlay_eco = read_active_overlay_scheme()
        .is_some_and(|g| g == POWER_OVERLAY_EFFICIENCY);
    let mut status = SYSTEM_POWER_STATUS::default();
    let battery_saver =
        unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.SystemStatusFlag == 1;
    Some(overlay_eco || battery_saver)
}

/// Toggles between Best Power Efficiency (`true`) and Balanced (`false`) overlay schemes via
/// `powrprof!PowerSetActiveOverlayScheme`. Returns `true` if Windows accepted the transition.
pub fn set_energy_saver_enabled(enable: bool) -> bool {
    let Some(set_fn) = powrprof_api().and_then(|a| a.set_active) else {
        return false;
    };
    let target = if enable {
        POWER_OVERLAY_EFFICIENCY
    } else {
        POWER_OVERLAY_BALANCED
    };
    unsafe { set_fn(target) == 0 }
}

/// Asynchronously switches Energy Saver mode on MTA and reconciles the live state afterwards.
pub fn set_energy_saver_enabled_async(
    enable: bool,
    on_done: impl FnOnce(Option<bool>) + Send + 'static,
) {
    submit_mta(move || {
        let ok = set_energy_saver_enabled(enable);
        if !ok {
            std::thread::spawn(|| {
                let _ = shell_win32::open_settings_uri("ms-settings:powersleep");
            });
        }
        let reconciled = read_energy_saver_enabled();
        on_done(reconciled);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_overlay_guids_and_live_query_are_valid() {
        assert_eq!(
            POWER_OVERLAY_EFFICIENCY,
            GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a)
        );
        assert_eq!(POWER_OVERLAY_BALANCED, GUID::zeroed());
        // Live query must never panic even on VM/desktop SKUs without overlay schemes.
        let _ = read_energy_saver_enabled();
    }
}
