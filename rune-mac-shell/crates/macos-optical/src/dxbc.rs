//! Precompiled DX12 shader bytecode (DXBC) loader and per-device miss tracking for
//! `macos-optical`.
//!
//! Each optical shader uses a self-contained `@group(0)` layout decoupled from Rune's internal
//! uber ABI. On Windows DX12 with `PASSTHROUGH_SHADERS`, precompiled stages compiled via
//! `cargo gc run -p macos-optical --example regen_optical_dxbc` load directly through
//! `Device::create_shader_module_passthrough` whenever their BLAKE3 WGSL hashes match.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use rune::wgpu;

#[cfg(target_os = "windows")]
use crate::dxbc_hash::{
    ANALYTIC_DOT_DXBC_WGSL_BLAKE3, BACKDROP_BLUR_DXBC_WGSL_BLAKE3, CONIC_WHEEL_DXBC_WGSL_BLAKE3,
    LIQUID_GLASS_DXBC_WGSL_BLAKE3, PROGRESSIVE_BLUR_DXBC_WGSL_BLAKE3,
    SQUIRCLE_ICON_DXBC_WGSL_BLAKE3,
};

#[cfg(target_os = "windows")]
const BACKDROP_BLUR: [&[u8]; 3] = [
    include_bytes!("../shaders/dxbc/backdrop_blur.vs.dxbc"),
    include_bytes!("../shaders/dxbc/backdrop_blur.fs_down.dxbc"),
    include_bytes!("../shaders/dxbc/backdrop_blur.fs_up.dxbc"),
];
#[cfg(target_os = "windows")]
const LIQUID_GLASS: [&[u8]; 2] = [
    include_bytes!("../shaders/dxbc/liquid_glass.vs.dxbc"),
    include_bytes!("../shaders/dxbc/liquid_glass.fs.dxbc"),
];
#[cfg(target_os = "windows")]
const PROGRESSIVE_BLUR: [&[u8]; 2] = [
    include_bytes!("../shaders/dxbc/progressive_blur.vs.dxbc"),
    include_bytes!("../shaders/dxbc/progressive_blur.fs.dxbc"),
];
#[cfg(target_os = "windows")]
const CONIC_WHEEL: [&[u8]; 2] = [
    include_bytes!("../shaders/dxbc/conic_wheel.vs.dxbc"),
    include_bytes!("../shaders/dxbc/conic_wheel.fs.dxbc"),
];
#[cfg(target_os = "windows")]
const SQUIRCLE_ICON: [&[u8]; 2] = [
    include_bytes!("../shaders/dxbc/squircle_icon.vs.dxbc"),
    include_bytes!("../shaders/dxbc/squircle_icon.fs.dxbc"),
];
#[cfg(target_os = "windows")]
const ANALYTIC_DOT: [&[u8]; 2] = [
    include_bytes!("../shaders/dxbc/analytic_dot.vs.dxbc"),
    include_bytes!("../shaders/dxbc/analytic_dot.fs.dxbc"),
];

/// Stable identity of a live `wgpu::Device` across separate `wgpu::Instance`s without retaining a
/// strong handle to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DeviceId {
    #[cfg(not(target_arch = "wasm32"))]
    Hal(usize),
    #[cfg(target_arch = "wasm32")]
    WebGpu,
}

impl DeviceId {
    #[allow(unsafe_code)]
    pub(crate) fn of(device: &wgpu::Device) -> Option<Self> {
        #[cfg(target_os = "windows")]
        // SAFETY: borrows the HAL device only to read its heap address as an identity key.
        if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() } {
            return Some(Self::Hal(std::ptr::from_ref(&*hal) as usize));
        }
        #[cfg(target_vendor = "apple")]
        // SAFETY: borrows the HAL device only to read its heap address as an identity key.
        if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Metal>() } {
            return Some(Self::Hal(std::ptr::from_ref(&*hal) as usize));
        }
        #[cfg(all(
            not(target_vendor = "apple"),
            not(target_arch = "wasm32"),
            not(target_os = "windows")
        ))]
        // SAFETY: borrows the HAL device only to read its heap address as an identity key.
        if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
            return Some(Self::Hal(std::ptr::from_ref(&*hal) as usize));
        }
        #[cfg(target_os = "android")]
        // SAFETY: borrows the HAL device only to read its heap address as an identity key.
        if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Gles>() } {
            return Some(Self::Hal(std::ptr::from_ref(&*hal) as usize));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = device;
            return Some(Self::WebGpu);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = device;
            None
        }
    }
}

/// Vertex + fragment `ShaderModule` pair (shared single WGSL module or split DXBC stages).
#[derive(Clone)]
pub(crate) struct Shaders {
    pub vertex: wgpu::ShaderModule,
    pub fragment: wgpu::ShaderModule,
}

impl Shaders {
    pub(crate) fn one(module: wgpu::ShaderModule) -> Self {
        Self {
            vertex: module.clone(),
            fragment: module,
        }
    }
}

#[cfg(target_os = "windows")]
fn miss_counts() -> &'static Mutex<HashMap<DeviceId, usize>> {
    static MISSES: OnceLock<Mutex<HashMap<DeviceId, usize>>> = OnceLock::new();
    MISSES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_os = "windows")]
pub(crate) fn note_miss(device: &wgpu::Device) {
    let Some(id) = DeviceId::of(device) else {
        return;
    };
    let mut map = miss_counts().lock().unwrap_or_else(|e| e.into_inner());
    let count = map.entry(id).or_insert(0);
    *count += 1;
}

#[cfg(target_os = "windows")]
pub(crate) fn clear_misses(id: DeviceId) {
    if let Ok(mut map) = miss_counts().lock() {
        map.remove(&id);
    }
}

/// Returns the number of optical pipelines that fell back from precompiled bytecode to runtime
/// shader compilation on `device`, or `None` when precompiled DXBC passthrough does not apply.
pub fn precompiled_misses(device: &wgpu::Device) -> Option<usize> {
    #[cfg(target_os = "windows")]
    {
        if device.adapter_info().backend != wgpu::Backend::Dx12
            || !device
                .features()
                .contains(wgpu::Features::PASSTHROUGH_SHADERS)
        {
            return None;
        }
        let id = DeviceId::of(device)?;
        let map = miss_counts().lock().unwrap_or_else(|e| e.into_inner());
        Some(map.get(&id).copied().unwrap_or(0))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device;
        None
    }
}

#[cfg(target_os = "windows")]
std::thread_local! {
    static FORCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(target_os = "windows")]
fn read_force_cell() -> Option<bool> {
    FORCE.with(|c| {
        let v = c.replace(None);
        c.set(v);
        v
    })
}

#[cfg(target_os = "windows")]
fn disable_dxbc_env() -> bool {
    let Ok(val) = std::env::var("RUNE_DISABLE_DXBC") else {
        return false;
    };
    matches!(val.trim(), "1" | "true" | "TRUE" | "yes" | "YES")
}

/// Returns whether precompiled DXBC loading is enabled (false under `RUNE_DISABLE_DXBC=1` or
/// `with_dxbc_enabled(false, ...)`).
#[cfg(target_os = "windows")]
pub(crate) fn enabled() -> bool {
    read_force_cell().unwrap_or_else(|| !disable_dxbc_env())
}

pub(crate) fn with_dxbc_enabled<R>(enabled_flag: bool, f: impl FnOnce() -> R) -> R {
    #[cfg(target_os = "windows")]
    {
        struct Restore(Option<bool>);
        impl Drop for Restore {
            fn drop(&mut self) {
                FORCE.with(|c| c.set(self.0));
            }
        }
        let _restore = Restore(FORCE.with(|c| c.replace(Some(enabled_flag))));
        f()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled_flag;
        f()
    }
}

#[cfg(target_os = "windows")]
fn compiled_from(wgsl: &str, recorded: &str, what: &str) -> bool {
    let now = blake3::hash(wgsl.replace("\r\n", "\n").as_bytes()).to_hex();
    if now.as_str() == recorded {
        return true;
    }
    eprintln!(
        "macos-optical: precompiled DX12 {what} shader was built from other WGSL \
         (recorded {recorded}, current {now}); compiling WGSL. Rebuild with \
         `cargo gc run -p macos-optical --example regen_optical_dxbc` on Windows"
    );
    false
}

/// Runs `make` under validation and internal error scopes, returning `None` if the driver refused
/// the precompiled pipeline.
#[cfg(target_os = "windows")]
pub(crate) fn checked<T>(
    device: &wgpu::Device,
    what: &str,
    otherwise: &str,
    make: impl FnOnce() -> T,
) -> Option<T> {
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let made = make();
    let refused = pollster::block_on(internal.pop()).or(pollster::block_on(validation.pop()));
    match refused {
        None => Some(made),
        Some(error) => {
            eprintln!("macos-optical: precompiled {what} shader was refused ({error}); {otherwise}");
            None
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn load_modules<T>(
    device: &wgpu::Device,
    blobs: &[(&'static [u8], &'static str)],
    what: &str,
    recorded_hash: &str,
    wgsl: &str,
    make_pipelines: impl FnOnce(&[wgpu::ShaderModule]) -> T,
) -> Option<T> {
    if device.adapter_info().backend != wgpu::Backend::Dx12
        || !device
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS)
        || !enabled()
    {
        return None;
    }
    if blobs.iter().any(|(b, _)| b.is_empty()) || !compiled_from(wgsl, recorded_hash, what) {
        note_miss(device);
        return None;
    }
    let module = |blob: &'static [u8], entry: &'static str| {
        // SAFETY: bytecode was generated by FXC from the exact Naga HLSL for this pass's WGSL
        // and standalone `@group(0)` layout (`compiled_from` verified the BLAKE3 hash above).
        unsafe {
            device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(what),
                entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                    name: entry.into(),
                    workgroup_size: (0, 0, 0),
                }]),
                dxil: Some(std::borrow::Cow::Borrowed(blob)),
                ..Default::default()
            })
        }
    };
    let modules: Vec<wgpu::ShaderModule> =
        blobs.iter().map(|&(b, e)| module(b, e)).collect();
    let res = checked(device, what, "compiling WGSL", || make_pipelines(&modules));
    if res.is_none() {
        note_miss(device);
    }
    res
}

#[cfg(target_os = "windows")]
pub(crate) fn backdrop_blur<T>(
    device: &wgpu::Device,
    wgsl: &str,
    make_pipelines: impl FnOnce(&[wgpu::ShaderModule]) -> T,
) -> Option<T> {
    let blobs = [
        (BACKDROP_BLUR[0], "vs"),
        (BACKDROP_BLUR[1], "fs_down"),
        (BACKDROP_BLUR[2], "fs_up"),
    ];
    load_modules(
        device,
        &blobs,
        "optical backdrop blur",
        BACKDROP_BLUR_DXBC_WGSL_BLAKE3,
        wgsl,
        make_pipelines,
    )
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn backdrop_blur<T>(
    _device: &wgpu::Device,
    _wgsl: &str,
    _make_pipelines: impl FnOnce(&[wgpu::ShaderModule]) -> T,
) -> Option<T> {
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn liquid_glass(device: &wgpu::Device, wgsl: &str) -> Option<Shaders> {
    let blobs = [(LIQUID_GLASS[0], "vs"), (LIQUID_GLASS[1], "fs")];
    load_modules(
        device,
        &blobs,
        "liquid glass",
        LIQUID_GLASS_DXBC_WGSL_BLAKE3,
        wgsl,
        |m| Shaders {
            vertex: m[0].clone(),
            fragment: m[1].clone(),
        },
    )
}

#[cfg(target_os = "windows")]
pub(crate) fn progressive_blur(device: &wgpu::Device, wgsl: &str) -> Option<Shaders> {
    let blobs = [(PROGRESSIVE_BLUR[0], "vs"), (PROGRESSIVE_BLUR[1], "fs")];
    load_modules(
        device,
        &blobs,
        "progressive blur",
        PROGRESSIVE_BLUR_DXBC_WGSL_BLAKE3,
        wgsl,
        |m| Shaders {
            vertex: m[0].clone(),
            fragment: m[1].clone(),
        },
    )
}

#[cfg(target_os = "windows")]
pub(crate) fn conic_wheel(device: &wgpu::Device, wgsl: &str) -> Option<Shaders> {
    let blobs = [(CONIC_WHEEL[0], "vs"), (CONIC_WHEEL[1], "fs")];
    load_modules(
        device,
        &blobs,
        "conic wheel",
        CONIC_WHEEL_DXBC_WGSL_BLAKE3,
        wgsl,
        |m| Shaders {
            vertex: m[0].clone(),
            fragment: m[1].clone(),
        },
    )
}

#[cfg(target_os = "windows")]
pub(crate) fn squircle_icon(device: &wgpu::Device, wgsl: &str) -> Option<Shaders> {
    let blobs = [(SQUIRCLE_ICON[0], "vs"), (SQUIRCLE_ICON[1], "fs")];
    load_modules(
        device,
        &blobs,
        "squircle icon",
        SQUIRCLE_ICON_DXBC_WGSL_BLAKE3,
        wgsl,
        |m| Shaders {
            vertex: m[0].clone(),
            fragment: m[1].clone(),
        },
    )
}

#[cfg(target_os = "windows")]
pub(crate) fn analytic_dot(device: &wgpu::Device, wgsl: &str) -> Option<Shaders> {
    let blobs = [(ANALYTIC_DOT[0], "vs"), (ANALYTIC_DOT[1], "fs")];
    load_modules(
        device,
        &blobs,
        "analytic dot",
        ANALYTIC_DOT_DXBC_WGSL_BLAKE3,
        wgsl,
        |m| Shaders {
            vertex: m[0].clone(),
            fragment: m[1].clone(),
        },
    )
}
