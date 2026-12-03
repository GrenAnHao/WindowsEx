//! Stage 5 + API Hardening: Event-driven CoreAudio volume, self-healing default endpoint,
//! active render device enumeration, and 3-role `IPolicyConfig` default output device switching.
//!
//! Uses `#[windows::core::implement(...)]` for:
//! - [`IAudioEndpointVolumeCallback`]: millisecond-latency volume/mute notifications from hardware
//!   keys, Volume Mixer, or external apps.
//! - [`IMMNotificationClient`]: hot-rebinds to the new default render (`eRender`, `eConsole`)
//!   endpoint and emits device-list refresh notifications whenever headphones, USB DACs,
//!   Bluetooth speakers, or DP/HDMI monitor audio devices connect/disconnect.
//!
//! Uses `#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]` for:
//! - `IPolicyConfig` (`PolicyConfigClient` `{870af99c-171d-4f9e-af0d-e63df40c2bc9}`): exact
//!   12-method vtable (3 `IUnknown` + 12 business slots = 15 function pointers, with
//!   `SetDefaultEndpoint` at slot 11) switching `eConsole`, `eMultimedia`, and `eCommunications`
//!   in lockstep.
//!
//! # Deadlock & Shutdown Safety
//! - `OnDefaultDeviceChanged` / `OnDeviceAdded` / `OnDeviceRemoved` / `OnDeviceStateChanged`
//!   **never** call back into WASAPI synchronously on the notification thread; they dispatch
//!   onto the OS MTA thread pool (`thread_pool::submit_mta` / `submit_mta_single_flight`).
//! - `Drop` marks the watcher stopped, skips COM unregistration if `RtlDllShutdownInProgress` is
//!   active, and otherwise unregisters both callbacks on an MTA worker.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole,
    IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, PCWSTR, implement};

use super::AudioVolumeEvent;
use super::raii_handles::is_process_shutting_down;
use super::thread_pool::{MtaComGuard, submit_mta, submit_mta_single_flight};

/// Single-flight guard preventing audio output device enumeration storms.
static AUDIO_DEVICES_BUSY: AtomicBool = AtomicBool::new(false);

/// Pure-Rust active audio playback endpoint descriptor (zero `windows::*` types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Converts a normalized CoreAudio scalar volume (`0.0..=1.0`) to an integer percentage (`0..=100`).
#[inline]
pub fn scalar_to_percent(scalar: f32) -> u8 {
    if !scalar.is_finite() {
        return 0;
    }
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Converts a percentage (`0..=100`) to a normalized CoreAudio scalar (`0.0..=1.0`).
#[inline]
pub fn percent_to_scalar(percent: u8) -> f32 {
    (percent.min(100) as f32) / 100.0
}

/// Wrapper marking MTA-created CoreAudio COM interface pointers `Send` so they can be stored in
/// mutex-protected state and released/unregistered cleanly from MTA thread-pool tasks.
///
/// # Safety
/// Every COM object placed in `MtaCom<T>` is created and accessed strictly on MTA
/// (`COINIT_MULTITHREADED`) threads where COM proxies are apartment-agile across all MTA threads.
struct MtaCom<T>(T);

unsafe impl<T> Send for MtaCom<T> {}

// ---------------------------------------------------------------------------
// Self-Healing Cached Default `IAudioEndpointVolume`
// ---------------------------------------------------------------------------

static CACHED_DEFAULT_ENDPOINT: OnceLock<Mutex<Option<MtaCom<IAudioEndpointVolume>>>> =
    OnceLock::new();

fn cached_endpoint_slot() -> &'static Mutex<Option<MtaCom<IAudioEndpointVolume>>> {
    CACHED_DEFAULT_ENDPOINT.get_or_init(|| Mutex::new(None))
}

/// Invalidates the cached default `IAudioEndpointVolume` so the next call rebinds to the
/// live default render device immediately (e.g., after hot-plugging or `IPolicyConfig` switch).
pub fn invalidate_cached_audio_endpoint() {
    if let Ok(mut guard) = cached_endpoint_slot().lock() {
        *guard = None;
    }
}

fn create_default_endpoint_volume(
    enumerator: &IMMDeviceEnumerator,
) -> Result<IAudioEndpointVolume, String> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("GetDefaultAudioEndpoint(eRender, eConsole) failed: {e}"))?;
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
        .map_err(|e| format!("IMMDevice::Activate(IAudioEndpointVolume) failed: {e}"))
}

fn acquire_fresh_default_endpoint() -> Result<IAudioEndpointVolume, String> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("CoCreateInstance(MMDeviceEnumerator) failed: {e}"))?;
    create_default_endpoint_volume(&enumerator)
}

fn with_self_healing_endpoint<R>(
    mut op: impl FnMut(&IAudioEndpointVolume) -> Result<R, String>,
) -> Result<R, String> {
    let _com = MtaComGuard::enter();

    let cached = {
        let mut guard = cached_endpoint_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_none()
            && let Ok(fresh) = acquire_fresh_default_endpoint()
        {
            *guard = Some(MtaCom(fresh));
        }
        guard.as_ref().map(|m| m.0.clone())
    };

    if let Some(ep) = cached {
        if let Ok(val) = op(&ep) {
            return Ok(val);
        }
        // Cached endpoint failed (e.g. headset unplugged or default device switched):
        // invalidate immediately and rebuild fresh!
        invalidate_cached_audio_endpoint();
    }

    let fresh = acquire_fresh_default_endpoint()?;
    let result = op(&fresh);
    if result.is_ok() {
        let mut guard = cached_endpoint_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = Some(MtaCom(fresh));
    }
    result
}

fn read_endpoint_event(
    endpoint: &IAudioEndpointVolume,
    device_changed: bool,
) -> Option<AudioVolumeEvent> {
    let scalar = unsafe { endpoint.GetMasterVolumeLevelScalar() }.ok()?;
    let muted = unsafe { endpoint.GetMute() }.ok()?.as_bool();
    Some(AudioVolumeEvent {
        volume_percent: scalar_to_percent(scalar),
        muted,
        device_changed,
    })
}

/// Reads the current default render endpoint's master volume and mute state on-demand with
/// automatic stale-endpoint self-healing.
///
/// Returns `None` gracefully on headless machines or when no audio output device is present.
pub fn read_current_audio() -> Option<AudioVolumeEvent> {
    with_self_healing_endpoint(|ep| {
        read_endpoint_event(ep, false)
            .ok_or_else(|| "IAudioEndpointVolume read failed".to_string())
    })
    .ok()
}

/// Sets the default render endpoint's master volume scalar (`0.0..=1.0`), automatically calling
/// `SetMute(false, null())` to unmute whenever volume is adjusted (unless `scalar == 0.0` and
/// caller explicitly mutes), with stale-endpoint self-healing on hot-plug.
pub fn set_master_volume_scalar(scalar: f32) -> Result<u8, String> {
    let clamped = if scalar.is_finite() {
        scalar.clamp(0.0, 1.0)
    } else {
        0.0
    };
    with_self_healing_endpoint(|ep| {
        unsafe { ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) }
            .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
        // Automatically unmute when the user drags the volume slider or scrolls volume up.
        if clamped > 0.0 {
            let _ = unsafe { ep.SetMute(false, std::ptr::null()) };
        }
        Ok(scalar_to_percent(clamped))
    })
}

/// Sets the default render endpoint's mute state with stale-endpoint self-healing.
pub fn set_master_mute(muted: bool) -> Result<bool, String> {
    with_self_healing_endpoint(|ep| {
        unsafe { ep.SetMute(muted, std::ptr::null()) }
            .map_err(|e| format!("SetMute failed: {e}"))?;
        Ok(muted)
    })
}

/// Sets the default render endpoint's master volume scalar (`0.0..=1.0`) and optionally updates
/// mute state in a single self-healing COM transaction.
pub fn set_master_volume_with_mute(scalar: f32, muted: Option<bool>) -> Result<u8, String> {
    let clamped = if scalar.is_finite() {
        scalar.clamp(0.0, 1.0)
    } else {
        0.0
    };
    with_self_healing_endpoint(|ep| {
        if let Some(m) = muted {
            unsafe { ep.SetMute(m, std::ptr::null()) }
                .map_err(|e| format!("SetMute failed: {e}"))?;
        }
        unsafe { ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) }
            .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
        Ok(scalar_to_percent(clamped))
    })
}

/// Adjusts the default render endpoint's master volume by `delta` (e.g. `±0.04`) with
/// stale-endpoint self-healing and returns the resulting rounded percentage (`0..=100`).
pub fn adjust_master_volume_scalar(delta: f32) -> Result<u8, String> {
    with_self_healing_endpoint(|ep| {
        let current = unsafe { ep.GetMasterVolumeLevelScalar() }
            .map_err(|e| format!("GetMasterVolumeLevelScalar failed: {e}"))?;
        let next = if delta.is_finite() {
            (current + delta).clamp(0.0, 1.0)
        } else {
            current.clamp(0.0, 1.0)
        };
        unsafe { ep.SetMasterVolumeLevelScalar(next, std::ptr::null()) }
            .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
        Ok(scalar_to_percent(next))
    })
}

/// Toggles the default render endpoint's mute state with stale-endpoint self-healing.
pub fn toggle_master_mute() -> Result<bool, String> {
    with_self_healing_endpoint(|ep| {
        let current = unsafe { ep.GetMute() }
            .map_err(|e| format!("GetMute failed: {e}"))?
            .as_bool();
        let next = !current;
        unsafe { ep.SetMute(next, std::ptr::null()) }
            .map_err(|e| format!("SetMute failed: {e}"))?;
        Ok(next)
    })
}

// ---------------------------------------------------------------------------
// Lock-Free Coalescing Async Volume / Mute Dispatch (OS MTA Thread Pool)
// ---------------------------------------------------------------------------

const AUDIO_PENDING_NO_VOLUME_BITS: u32 = u32::MAX;
const AUDIO_PENDING_NO_MUTE: u8 = u8::MAX;

static AUDIO_PENDING_VOLUME_BITS: AtomicU32 = AtomicU32::new(AUDIO_PENDING_NO_VOLUME_BITS);
static AUDIO_PENDING_MUTE: AtomicU8 = AtomicU8::new(AUDIO_PENDING_NO_MUTE);
static AUDIO_WRITE_ACTIVE: AtomicBool = AtomicBool::new(false);

fn encode_pending_volume_bits(scalar: f32) -> u32 {
    let clamped = if scalar.is_finite() {
        scalar.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bits = clamped.to_bits();
    debug_assert_ne!(bits, AUDIO_PENDING_NO_VOLUME_BITS);
    bits
}

fn schedule_pending_audio_drain() {
    if AUDIO_WRITE_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    submit_mta(drain_pending_audio_writes);
}

fn drain_pending_audio_writes() {
    loop {
        let mute_cmd = AUDIO_PENDING_MUTE.swap(AUDIO_PENDING_NO_MUTE, Ordering::AcqRel);
        let vol_bits =
            AUDIO_PENDING_VOLUME_BITS.swap(AUDIO_PENDING_NO_VOLUME_BITS, Ordering::AcqRel);
        if mute_cmd != AUDIO_PENDING_NO_MUTE || vol_bits != AUDIO_PENDING_NO_VOLUME_BITS {
            let mute_opt = (mute_cmd != AUDIO_PENDING_NO_MUTE).then_some(mute_cmd != 0);
            let vol_opt = (vol_bits != AUDIO_PENDING_NO_VOLUME_BITS)
                .then(|| f32::from_bits(vol_bits).clamp(0.0, 1.0));
            let _ = with_self_healing_endpoint(|ep| {
                if let Some(m) = mute_opt {
                    unsafe { ep.SetMute(m, std::ptr::null()) }
                        .map_err(|e| format!("SetMute failed: {e}"))?;
                }
                if let Some(scalar) = vol_opt {
                    unsafe { ep.SetMasterVolumeLevelScalar(scalar, std::ptr::null()) }
                        .map_err(|e| format!("SetMasterVolumeLevelScalar failed: {e}"))?;
                }
                Ok(())
            });
        }

        AUDIO_WRITE_ACTIVE.store(false, Ordering::Release);
        let has_more = AUDIO_PENDING_VOLUME_BITS.load(Ordering::Acquire)
            != AUDIO_PENDING_NO_VOLUME_BITS
            || AUDIO_PENDING_MUTE.load(Ordering::Acquire) != AUDIO_PENDING_NO_MUTE;
        if !has_more
            || AUDIO_WRITE_ACTIVE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            break;
        }
    }
}

/// Schedules a lock-free latest-value-wins asynchronous master volume (and optional mute) update
/// on the OS MTA thread pool, coalescing rapid slider drags without ever touching COM on the UI
/// thread.
pub fn request_master_volume_with_mute_async(scalar: f32, muted: Option<bool>) {
    let bits = encode_pending_volume_bits(scalar);
    AUDIO_PENDING_VOLUME_BITS.store(bits, Ordering::Release);
    if let Some(m) = muted {
        AUDIO_PENDING_MUTE.store(u8::from(m), Ordering::Release);
    }
    schedule_pending_audio_drain();
}

/// Schedules a lock-free latest-value-wins asynchronous master volume update (`0.0..=1.0`) on the
/// OS MTA thread pool without changing mute state.
pub fn request_master_volume_async(scalar: f32) {
    request_master_volume_with_mute_async(scalar, None);
}

/// Schedules a lock-free latest-value-wins asynchronous mute state update on the OS MTA pool.
pub fn request_mute_async(muted: bool) {
    AUDIO_PENDING_MUTE.store(u8::from(muted), Ordering::Release);
    schedule_pending_audio_drain();
}

// ---------------------------------------------------------------------------
// Active Playback Output Device Enumeration (`IMMDeviceEnumerator`)
// ---------------------------------------------------------------------------

fn read_device_id(device: &IMMDevice) -> Option<String> {
    let raw = unsafe { device.GetId() }.ok()?;
    if raw.0.is_null() {
        return None;
    }
    let s = unsafe { raw.to_string() }.ok();
    unsafe {
        CoTaskMemFree(Some(raw.0.cast::<c_void>()));
    }
    s.filter(|id| !id.is_empty())
}

fn read_device_friendly_name(device: &IMMDevice, fallback_id: &str) -> String {
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .ok()
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName).ok())
            .map(|prop| prop.to_string().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_id.to_string())
    }
}

/// Enumerates all active audio playback endpoints (`eRender`, `DEVICE_STATE_ACTIVE`) and flags
/// the current default `eConsole` playback device (`is_default == true`).
///
/// Returns an empty vector gracefully when no audio devices exist.
pub fn enumerate_output_devices() -> Vec<AudioOutputDevice> {
    let _com = MtaComGuard::enter();
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }) else {
        return Vec::new();
    };

    let default_id = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .ok()
        .and_then(|dev| read_device_id(&dev));

    let Ok(collection) = (unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) })
    else {
        return Vec::new();
    };

    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    let mut devices = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let Ok(dev) = (unsafe { collection.Item(idx) }) else {
            continue;
        };
        let Some(id) = read_device_id(&dev) else {
            continue;
        };
        let is_default = default_id.as_deref() == Some(id.as_str());
        let name = read_device_friendly_name(&dev, &id);
        devices.push(AudioOutputDevice {
            id,
            name,
            is_default,
        });
    }

    // Keep default device at the top for quick scanning, then sort alphabetically.
    devices.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    devices
}

/// Triggers a single-flight asynchronous enumeration of active audio playback devices on MTA.
pub fn enumerate_output_devices_async(
    on_done: impl FnOnce(Vec<AudioOutputDevice>) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&AUDIO_DEVICES_BUSY, move || {
        let devices = enumerate_output_devices();
        on_done(devices);
    })
}

// ---------------------------------------------------------------------------
// `IPolicyConfig` Private COM Interface (3-Role Default Endpoint Switching)
// ---------------------------------------------------------------------------

/// `CLSID_PolicyConfigClient` (`{870af99c-171d-4f9e-af0d-e63df40c2bc9}`).
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Undocumented Windows Vista–11 `IPolicyConfig` COM interface used by Windows Sound Control Panel
/// to switch the default audio playback endpoint across all roles.
///
/// VTable layout MUST remain strictly 3 (`IUnknown`) + 12 = 15 function pointers, placing
/// `SetDefaultEndpoint` at the exact 11th business slot (0-based vtable index 13).
#[allow(non_snake_case, dead_code)]
mod policy_config_iface {
    use std::ffi::c_void;
    use windows::Win32::Media::Audio::ERole;
    use windows::core::{HRESULT, PCWSTR};

    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn GetMixFormat(&self, dev: PCWSTR, fmt: *mut *mut c_void) -> HRESULT;
        fn GetDeviceFormat(&self, dev: PCWSTR, default: i32, fmt: *mut *mut c_void) -> HRESULT;
        fn ResetDeviceFormat(&self, dev: PCWSTR) -> HRESULT;
        fn SetDeviceFormat(&self, dev: PCWSTR, a: *mut c_void, b: *mut c_void) -> HRESULT;
        fn GetProcessingPeriod(
            &self,
            dev: PCWSTR,
            default: i32,
            a: *mut i64,
            b: *mut i64,
        ) -> HRESULT;
        fn SetProcessingPeriod(&self, dev: PCWSTR, a: *mut i64) -> HRESULT;
        fn GetShareMode(&self, dev: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn SetShareMode(&self, dev: PCWSTR, mode: *mut c_void) -> HRESULT;
        fn GetPropertyValue(
            &self,
            dev: PCWSTR,
            fx: i32,
            key: *const c_void,
            val: *mut c_void,
        ) -> HRESULT;
        fn SetPropertyValue(
            &self,
            dev: PCWSTR,
            fx: i32,
            key: *const c_void,
            val: *mut c_void,
        ) -> HRESULT;
        fn SetDefaultEndpoint(&self, wsz_device_id: PCWSTR, role: ERole) -> HRESULT;
        fn SetEndpointVisibility(&self, dev: PCWSTR, visible: i32) -> HRESULT;
    }

    #[inline]
    pub unsafe fn call_set_default_endpoint(
        policy: &IPolicyConfig,
        wsz_device_id: PCWSTR,
        role: ERole,
    ) -> HRESULT {
        unsafe { policy.SetDefaultEndpoint(wsz_device_id, role) }
    }
}

use policy_config_iface::{IPolicyConfig, call_set_default_endpoint};
#[cfg(test)]
use policy_config_iface::IPolicyConfig_Vtbl;

/// Switches the Windows default audio playback endpoint to `device_id` across ALL three roles
/// (`eConsole`, `eMultimedia`, `eCommunications`) via `PolicyConfigClient` / `IPolicyConfig`.
///
/// Silently returns `false` on any COM creation or invocation error without ever panicking.
pub fn set_default_output_device(device_id: &str) -> bool {
    if device_id.trim().is_empty() {
        return false;
    }
    let _com = MtaComGuard::enter();
    let Ok(policy) = (unsafe {
        CoCreateInstance::<_, IPolicyConfig>(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
    }) else {
        return false;
    };

    let wide_id: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
    let pw = PCWSTR(wide_id.as_ptr());
    let all_ok = [eConsole, eMultimedia, eCommunications]
        .into_iter()
        .all(|role| unsafe { call_set_default_endpoint(&policy, pw, role) }.is_ok());
    if all_ok {
        invalidate_cached_audio_endpoint();
    }
    all_ok
}

/// Switches the default audio playback endpoint asynchronously on MTA and reconciles both the
/// active output device list and the new endpoint's volume/mute snapshot.
pub fn set_default_output_device_async(
    device_id: String,
    on_done: impl FnOnce(bool, Vec<AudioOutputDevice>, Option<AudioVolumeEvent>) + Send + 'static,
) {
    submit_mta(move || {
        let ok = set_default_output_device(&device_id);
        let devices = enumerate_output_devices();
        let vol = read_current_audio().map(|mut evt| {
            evt.device_changed = true;
            evt
        });
        on_done(ok, devices, vol);
    });
}

// ---------------------------------------------------------------------------
// Event-Driven CoreAudio Watcher (`IAudioEndpointVolumeCallback` + `IMMNotificationClient`)
// ---------------------------------------------------------------------------

#[implement(IAudioEndpointVolumeCallback)]
struct EndpointVolumeCallback {
    stopped: Arc<AtomicBool>,
    emit: Arc<dyn Fn(AudioVolumeEvent) + Send + Sync>,
}

impl IAudioEndpointVolumeCallback_Impl for EndpointVolumeCallback_Impl {
    fn OnNotify(
        &self,
        pnotify: *mut AUDIO_VOLUME_NOTIFICATION_DATA,
    ) -> windows_core::Result<()> {
        if self.stopped.load(Ordering::Acquire) || pnotify.is_null() {
            return Ok(());
        }
        // SAFETY: CoreAudio guarantees `pnotify` points to a valid `AUDIO_VOLUME_NOTIFICATION_DATA`
        // structure for the duration of `OnNotify`.
        let data = unsafe { &*pnotify };
        let event = AudioVolumeEvent {
            volume_percent: scalar_to_percent(data.fMasterVolume),
            muted: data.bMuted.as_bool(),
            device_changed: false,
        };
        (self.emit)(event);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceNotificationClient {
    stopped: Arc<AtomicBool>,
    on_default_render_changed: Arc<dyn Fn() + Send + Sync>,
    on_devices_topology_changed: Arc<dyn Fn() + Send + Sync>,
}

impl IMMNotificationClient_Impl for DeviceNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows_core::Result<()> {
        if !self.stopped.load(Ordering::Acquire) {
            (self.on_devices_topology_changed)();
        }
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows_core::Result<()> {
        if !self.stopped.load(Ordering::Acquire) {
            (self.on_devices_topology_changed)();
        }
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows_core::Result<()> {
        if !self.stopped.load(Ordering::Acquire) {
            (self.on_devices_topology_changed)();
        }
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows_core::Result<()> {
        if !self.stopped.load(Ordering::Acquire) && flow == eRender && role == eConsole {
            invalidate_cached_audio_endpoint();
            (self.on_default_render_changed)();
            (self.on_devices_topology_changed)();
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows_core::Result<()> {
        Ok(())
    }
}

struct ActiveVolumeRegistration {
    endpoint: MtaCom<IAudioEndpointVolume>,
    callback: MtaCom<IAudioEndpointVolumeCallback>,
}

impl ActiveVolumeRegistration {
    fn unregister(self) {
        if !is_process_shutting_down() {
            unsafe {
                let _ = self.endpoint.0.UnregisterControlChangeNotify(&self.callback.0);
            }
        }
    }
}

struct ActiveEnumeratorRegistration {
    enumerator: MtaCom<IMMDeviceEnumerator>,
    client: MtaCom<IMMNotificationClient>,
}

impl ActiveEnumeratorRegistration {
    fn unregister(self) {
        if !is_process_shutting_down() {
            unsafe {
                let _ = self
                    .enumerator
                    .0
                    .UnregisterEndpointNotificationCallback(&self.client.0);
            }
        }
    }
}

#[derive(Default)]
struct AudioWatcherBindings {
    enumerator_reg: Option<ActiveEnumeratorRegistration>,
    volume_reg: Option<ActiveVolumeRegistration>,
}

struct AudioWatcherInner {
    stopped: Arc<AtomicBool>,
    rebind_gen: AtomicU64,
    emit: Arc<dyn Fn(AudioVolumeEvent) + Send + Sync>,
    emit_devices: Option<Arc<dyn Fn(Vec<AudioOutputDevice>) + Send + Sync>>,
    bindings: Mutex<AudioWatcherBindings>,
}

impl AudioWatcherInner {
    fn bind_endpoint_checked(self: &Arc<Self>, expected_gen: u64, device_changed: bool) {
        if self.stopped.load(Ordering::Acquire)
            || is_process_shutting_down()
            || self.rebind_gen.load(Ordering::Acquire) != expected_gen
        {
            return;
        }

        let enumerator = {
            let guard = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            guard.enumerator_reg.as_ref().map(|r| r.enumerator.0.clone())
        };
        let Some(enumerator) = enumerator else {
            return;
        };

        let prev_vol = {
            let mut guard = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            guard.volume_reg.take()
        };
        if let Some(prev) = prev_vol {
            prev.unregister();
        }

        if self.stopped.load(Ordering::Acquire)
            || self.rebind_gen.load(Ordering::Acquire) != expected_gen
        {
            return;
        }

        let Ok(endpoint) = create_default_endpoint_volume(&enumerator) else {
            return;
        };
        let callback: IAudioEndpointVolumeCallback = EndpointVolumeCallback {
            stopped: Arc::clone(&self.stopped),
            emit: Arc::clone(&self.emit),
        }
        .into();
        if unsafe { endpoint.RegisterControlChangeNotify(&callback) }.is_err() {
            return;
        }

        let initial_evt = read_endpoint_event(&endpoint, device_changed);
        let new_reg = ActiveVolumeRegistration {
            endpoint: MtaCom(endpoint),
            callback: MtaCom(callback),
        };

        let abandoned = {
            let mut guard = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire)
                || self.rebind_gen.load(Ordering::Acquire) != expected_gen
            {
                Some(new_reg)
            } else {
                guard.volume_reg = Some(new_reg);
                None
            }
        };
        if let Some(stale) = abandoned {
            stale.unregister();
            return;
        }

        if let Some(evt) = initial_evt
            && !self.stopped.load(Ordering::Acquire)
        {
            (self.emit)(evt);
        }
    }

    fn schedule_rebind(self: &Arc<Self>, device_changed: bool) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let generation = self.rebind_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let inner = Arc::clone(self);
        submit_mta(move || {
            inner.bind_endpoint_checked(generation, device_changed);
        });
    }

    fn schedule_devices_refresh(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }
        let Some(emit_devices) = self.emit_devices.as_ref().map(Arc::clone) else {
            return;
        };
        let stopped = Arc::clone(&self.stopped);
        let _ = enumerate_output_devices_async(move |devices| {
            if !stopped.load(Ordering::Acquire) && !is_process_shutting_down() {
                (emit_devices)(devices);
            }
        });
    }

    fn init_on_mta(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) || is_process_shutting_down() {
            return;
        }

        let Ok(enumerator) = (unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }) else {
            return;
        };

        let weak_inner = Arc::downgrade(self);
        let on_default_render_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(inner) = weak_inner.upgrade() {
                inner.schedule_rebind(true);
            }
        });
        let weak_inner_dev = Arc::downgrade(self);
        let on_devices_topology_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(inner) = weak_inner_dev.upgrade() {
                inner.schedule_devices_refresh();
            }
        });
        let client: IMMNotificationClient = DeviceNotificationClient {
            stopped: Arc::clone(&self.stopped),
            on_default_render_changed,
            on_devices_topology_changed,
        }
        .into();

        if unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.is_err() {
            return;
        }

        let reg = ActiveEnumeratorRegistration {
            enumerator: MtaCom(enumerator),
            client: MtaCom(client),
        };
        let abandoned = {
            let mut guard = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                Some(reg)
            } else {
                guard.enumerator_reg = Some(reg);
                None
            }
        };
        if let Some(stale) = abandoned {
            stale.unregister();
            return;
        }

        let generation = self.rebind_gen.load(Ordering::Acquire);
        self.bind_endpoint_checked(generation, false);
        self.schedule_devices_refresh();
    }

    fn teardown_on_mta(&self) {
        let (vol_reg, enum_reg) = {
            let mut guard = self.bindings.lock().unwrap_or_else(|e| e.into_inner());
            (guard.volume_reg.take(), guard.enumerator_reg.take())
        };
        if let Some(vol) = vol_reg {
            vol.unregister();
        }
        if let Some(en) = enum_reg {
            en.unregister();
        }
    }
}

/// RAII handle for the live CoreAudio volume + default-device + output-device-list watcher.
pub struct AudioEndpointWatcher {
    inner: Arc<AudioWatcherInner>,
}

impl AudioEndpointWatcher {
    /// Starts event-driven CoreAudio monitoring asynchronously on the OS MTA thread pool.
    pub fn start(emit: Arc<dyn Fn(AudioVolumeEvent) + Send + Sync>) -> Self {
        Self::start_with_devices(emit, None)
    }

    /// Starts event-driven CoreAudio monitoring with an optional callback receiving refreshed
    /// active render device lists (`Vec<AudioOutputDevice>`) on startup and topology changes.
    pub fn start_with_devices(
        emit: Arc<dyn Fn(AudioVolumeEvent) + Send + Sync>,
        emit_devices: Option<Arc<dyn Fn(Vec<AudioOutputDevice>) + Send + Sync>>,
    ) -> Self {
        let inner = Arc::new(AudioWatcherInner {
            stopped: Arc::new(AtomicBool::new(false)),
            rebind_gen: AtomicU64::new(0),
            emit,
            emit_devices,
            bindings: Mutex::new(AudioWatcherBindings::default()),
        });
        let init_inner = Arc::clone(&inner);
        submit_mta(move || {
            init_inner.init_on_mta();
        });
        Self { inner }
    }

    /// Triggers an asynchronous rebind & fresh volume snapshot read (e.g., after wake from sleep).
    pub fn refresh_async(&self) {
        self.inner.schedule_rebind(false);
        self.inner.schedule_devices_refresh();
    }
}

impl Drop for AudioEndpointWatcher {
    fn drop(&mut self) {
        self.inner.stopped.store(true, Ordering::Release);
        if is_process_shutting_down() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        submit_mta(move || {
            inner.teardown_on_mta();
        });
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn ipolicy_config_vtable_has_exact_15_slots_and_set_default_at_slot_11() {
        let ptr_size = size_of::<usize>();
        // IUnknown (3 slots: QueryInterface, AddRef, Release) + 12 IPolicyConfig methods = 15 pointers.
        assert_eq!(
            size_of::<IPolicyConfig_Vtbl>(),
            (3 + 12) * ptr_size,
            "IPolicyConfig_Vtbl must contain exactly 3 (IUnknown) + 12 = 15 function pointers"
        );
        // Business slot 11 (1-based) => 0-based business index 10 => vtable slot index 3 + 10 = 13.
        assert_eq!(
            offset_of!(IPolicyConfig_Vtbl, SetDefaultEndpoint),
            (3 + 10) * ptr_size,
            "SetDefaultEndpoint must land precisely on business slot 11 (vtable index 13)"
        );
        assert_eq!(
            offset_of!(IPolicyConfig_Vtbl, SetEndpointVisibility),
            (3 + 11) * ptr_size,
            "SetEndpointVisibility must land precisely on business slot 12 (vtable index 14)"
        );
    }

    #[test]
    fn scalar_and_percent_conversions_clamp_cleanly() {
        assert_eq!(scalar_to_percent(-0.5), 0);
        assert_eq!(scalar_to_percent(0.0), 0);
        assert_eq!(scalar_to_percent(0.496), 50);
        assert_eq!(scalar_to_percent(1.0), 100);
        assert_eq!(scalar_to_percent(1.5), 100);
        assert_eq!(scalar_to_percent(f32::NAN), 0);
        assert_eq!(scalar_to_percent(f32::INFINITY), 0);

        assert!((percent_to_scalar(0) - 0.0).abs() < 1e-6);
        assert!((percent_to_scalar(50) - 0.5).abs() < 1e-6);
        assert!((percent_to_scalar(100) - 1.0).abs() < 1e-6);
        assert!((percent_to_scalar(250) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn read_current_audio_enumerate_devices_and_watcher_lifecycle_are_safe() {
        let initial = read_current_audio();
        if let Some(evt) = initial {
            assert!(evt.volume_percent <= 100);
        }

        let devices = enumerate_output_devices();
        let default_count = devices.iter().filter(|d| d.is_default).count();
        assert!(
            default_count <= 1,
            "at most one active playback device may be flagged default"
        );
        // Invalid empty device ID must degrade cleanly to false without panicking.
        assert!(!set_default_output_device(""));

        let (tx, rx) = mpsc::channel::<AudioVolumeEvent>();
        let watcher = AudioEndpointWatcher::start(Arc::new(move |evt| {
            let _ = tx.send(evt);
        }));
        if initial.is_some() {
            let received = rx.recv_timeout(Duration::from_secs(3));
            assert!(
                received.is_ok(),
                "watcher should emit initial AudioVolumeEvent when an audio endpoint exists"
            );
        }
        drop(watcher);

        // Repeated cache invalidation + live reads must rebind cleanly without panicking.
        for _ in 0..8 {
            invalidate_cached_audio_endpoint();
            let _ = read_current_audio();
        }
        assert_ne!(encode_pending_volume_bits(0.0), AUDIO_PENDING_NO_VOLUME_BITS);
        assert_ne!(encode_pending_volume_bits(1.0), AUDIO_PENDING_NO_VOLUME_BITS);
        assert_eq!(encode_pending_volume_bits(f32::NAN), 0.0_f32.to_bits());
        assert_eq!(encode_pending_volume_bits(1.5), 1.0_f32.to_bits());
    }
}
