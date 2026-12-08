//! Dedicated background STA 3-tier HD icon extractor + `128x128x64` `Texture2DArray`
//! allocator with LRU eviction and per-slice hardware mipmap generation (`LOD 2.5` silhouette
//! shadow support).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use shell_win32::{
    OwnedHandle, extract_icon_from_apps_folder, extract_icon_from_hwnd, extract_icon_from_path,
    extract_uwp_unplated_icon,
};
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
use windows::Win32::Graphics::Direct3D::D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_TEX2D_ARRAY_SRV, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowThreadProcessId,
};
use windows::core::{BOOL, PWSTR};

use super::bus::{BusEvent, LockFreeShellBus};
use super::overlay_scene::StageGpuShared;

/// Width/height of every icon layer in `Texture2DArray`.
pub(super) const STAGE_ICON_SIZE: u32 = 128;
/// Fixed capacity of GPU `Texture2DArray` icon layers (`64`).
pub(super) const STAGE_ICON_ARRAY_CAPACITY: usize = 64;

#[derive(Clone, Debug)]
pub(super) struct IconExtractRequest {
    pub(super) app_key: String,
    pub(super) hwnd: isize,
}

/// Manages 64 slices in the `128x128x64` `Texture2DArray` with reference counts + LRU eviction.
#[derive(Debug)]
pub struct IconArrayAllocator {
    key_to_slice: HashMap<String, u32>,
    slice_to_key: Vec<Option<String>>,
    refcounts: Vec<u32>,
    lru_order: VecDeque<u32>,
}

impl IconArrayAllocator {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            key_to_slice: HashMap::new(),
            slice_to_key: vec![None; cap],
            refcounts: vec![0; cap],
            lru_order: VecDeque::with_capacity(cap),
        }
    }

    pub fn slice_for_key(&self, app_key: &str) -> Option<u32> {
        self.key_to_slice.get(app_key).copied()
    }

    /// Acquires or allocates a slice in `[0..capacity)` for `app_key`, evicting the least-recently
    /// used unreferenced (`refcount == 0`, falling back to oldest overall if all active) slice.
    /// Returns `(slice_idx, needs_upload)`.
    pub fn acquire_or_allocate(&mut self, app_key: &str) -> (u32, bool) {
        if let Some(&slice_idx) = self.key_to_slice.get(app_key) {
            self.refcounts[slice_idx as usize] = self.refcounts[slice_idx as usize].saturating_add(1);
            self.touch_lru(slice_idx);
            return (slice_idx, false);
        }

        let target_slice = if let Some(free_idx) = self.slice_to_key.iter().position(Option::is_none) {
            free_idx as u32
        } else if let Some(pos) = self
            .lru_order
            .iter()
            .position(|&s| self.refcounts[s as usize] == 0)
        {
            let victim = self.lru_order.remove(pos).unwrap_or(0);
            if let Some(old_key) = self.slice_to_key[victim as usize].take() {
                self.key_to_slice.remove(&old_key);
            }
            victim
        } else {
            let victim = self.lru_order.pop_front().unwrap_or(0);
            if let Some(old_key) = self.slice_to_key[victim as usize].take() {
                self.key_to_slice.remove(&old_key);
            }
            self.refcounts[victim as usize] = 0;
            victim
        };

        self.slice_to_key[target_slice as usize] = Some(app_key.to_string());
        self.key_to_slice.insert(app_key.to_string(), target_slice);
        self.refcounts[target_slice as usize] = 1;
        self.touch_lru(target_slice);
        (target_slice, true)
    }

    /// Decrements reference count when a card using `app_key` closes (cached pixels remain reusable
    /// in VRAM until evicted by LRU).
    pub fn release_ref(&mut self, app_key: &str) {
        if let Some(&slice_idx) = self.key_to_slice.get(app_key) {
            let slot = &mut self.refcounts[slice_idx as usize];
            *slot = slot.saturating_sub(1);
        }
    }

    pub fn active_entries(&self) -> usize {
        self.key_to_slice.len()
    }

    fn touch_lru(&mut self, slice_idx: u32) {
        self.lru_order.retain(|&s| s != slice_idx);
        self.lru_order.push_back(slice_idx);
    }
}

/// GPU-side `128x128x64` mipmapped `Texture2DArray` storing premultiplied BGRA app icons.
pub(super) struct IconArrayGpuCache {
    tex: ID3D11Texture2D,
    pub(super) srv: ID3D11ShaderResourceView,
    mip_levels: u32,
    allocator: IconArrayAllocator,
    uploaded_keys: HashSet<String>,
    pending_keys: HashSet<String>,
    cpu_cache: HashMap<String, Vec<u8>>,
}

impl IconArrayGpuCache {
    pub(super) fn new(gpu: &StageGpuShared) -> Result<Self, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: STAGE_ICON_SIZE,
            Height: STAGE_ICON_SIZE,
            MipLevels: 0,
            ArraySize: STAGE_ICON_ARRAY_CAPACITY as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            ..Default::default()
        };
        let mut tex_opt = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) }
            .map_err(|e| format!("CreateTexture2D(icon_array): {e}"))?;
        let tex = tex_opt.ok_or_else(|| "null icon_array tex".to_string())?;

        let mut actual_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            tex.GetDesc(&mut actual_desc);
        }
        let mip_levels = actual_desc.MipLevels.max(1);

        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: u32::MAX,
                    FirstArraySlice: 0,
                    ArraySize: STAGE_ICON_ARRAY_CAPACITY as u32,
                },
            },
        };
        let mut srv_opt = None;
        unsafe { gpu.device.CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv_opt)) }
            .map_err(|e| format!("CreateSRV(icon_array): {e}"))?;
        let srv = srv_opt.ok_or_else(|| "null icon_array srv".to_string())?;

        let cache = Self {
            tex,
            srv,
            mip_levels,
            allocator: IconArrayAllocator::new(STAGE_ICON_ARRAY_CAPACITY),
            uploaded_keys: HashSet::new(),
            pending_keys: HashSet::new(),
            cpu_cache: HashMap::new(),
        };
        // Pre-seed slice 0 with a neutral rounded placeholder tile so unassigned badges never fail.
        let placeholder = default_placeholder_128_bgra();
        let _ = cache.upload_slice_bytes(gpu, 0, &placeholder);
        Ok(cache)
    }

    /// Resolves `slice_idx` for `app_key`, returning slice `0` until async extraction finishes.
    pub(super) fn resolve_or_enqueue(
        &mut self,
        gpu: &StageGpuShared,
        app_key: &str,
        hwnd: isize,
        worker: &StaIconWorker,
    ) -> u32 {
        if app_key.is_empty() {
            return 0;
        }
        let (slice_idx, need_slot_upload) = self.allocator.acquire_or_allocate(app_key);
        if need_slot_upload || !self.uploaded_keys.contains(app_key) {
            if let Some(cached) = self.cpu_cache.get(app_key).cloned() {
                if self.upload_slice_bytes(gpu, slice_idx, &cached).is_ok() {
                    self.uploaded_keys.insert(app_key.to_string());
                }
            } else if self.pending_keys.insert(app_key.to_string()) {
                worker.request(IconExtractRequest {
                    app_key: app_key.to_string(),
                    hwnd,
                });
            }
        }
        slice_idx
    }

    pub(super) fn release_ref(&mut self, app_key: &str) {
        if !app_key.is_empty() {
            self.allocator.release_ref(app_key);
        }
    }

    /// Handles `BusEvent::IconTextureReady` strictly on `T4` by uploading mip0 and generating mips
    /// for the assigned array slice alone.
    pub(super) fn on_icon_ready(
        &mut self,
        gpu: &StageGpuShared,
        app_key: &str,
        bgra_mip0_128: Vec<u8>,
    ) -> bool {
        self.pending_keys.remove(app_key);
        let expected_bytes = (STAGE_ICON_SIZE * STAGE_ICON_SIZE * 4) as usize;
        if bgra_mip0_128.len() != expected_bytes {
            return false;
        }
        self.cpu_cache.insert(app_key.to_string(), bgra_mip0_128.clone());
        let Some(slice_idx) = self.allocator.slice_for_key(app_key) else {
            return false;
        };
        if self.upload_slice_bytes(gpu, slice_idx, &bgra_mip0_128).is_ok() {
            self.uploaded_keys.insert(app_key.to_string());
            true
        } else {
            false
        }
    }

    fn upload_slice_bytes(
        &self,
        gpu: &StageGpuShared,
        slice_idx: u32,
        bgra_128: &[u8],
    ) -> Result<(), String> {
        let row_pitch = STAGE_ICON_SIZE * 4;
        let subres = slice_idx * self.mip_levels; // D3D11CalcSubresource(0, slice_idx, mip_levels)
        unsafe {
            gpu.context.UpdateSubresource(
                &self.tex,
                subres,
                None,
                bgra_128.as_ptr().cast(),
                row_pitch,
                0,
            );
        }

        // Generate mipmaps ONLY for `slice_idx` so LOD 2.5 contour shadows stay valid cleanly.
        let single_srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: u32::MAX,
                    FirstArraySlice: slice_idx,
                    ArraySize: 1,
                },
            },
        };
        let mut slice_srv = None;
        unsafe {
            gpu.device
                .CreateShaderResourceView(&self.tex, Some(&single_srv_desc), Some(&mut slice_srv))
        }
        .map_err(|e| format!("CreateSRV(slice {slice_idx}): {e}"))?;
        if let Some(srv) = slice_srv {
            unsafe {
                gpu.context.GenerateMips(&srv);
            }
        }
        Ok(())
    }
}

/// Optional lock-free lookup callback reusing Dock / AppsLauncher high-resolution cached RGBA icons.
pub type DockIconLookupFn =
    Arc<dyn Fn(isize, &str) -> Option<(u32, u32, Vec<u8>)> + Send + Sync>;

/// Converts straight RGBA8888 pixels into `128×128` premultiplied BGRA8888 for `Texture2DArray` upload.
pub fn straight_rgba_to_premul_bgra_128(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || rgba.len() < expected {
        return None;
    }
    let mut bgra = Vec::with_capacity(expected);
    for px in rgba[..expected].as_chunks::<4>().0 {
        let a = px[3] as u32;
        let r = ((px[0] as u32 * a + 127) / 255) as u8;
        let g = ((px[1] as u32 * a + 127) / 255) as u8;
        let b = ((px[2] as u32 * a + 127) / 255) as u8;
        bgra.extend_from_slice(&[b, g, r, px[3]]);
    }
    Some(resize_premul_bgra_bilinear(
        &bgra,
        w,
        h,
        STAGE_ICON_SIZE,
        STAGE_ICON_SIZE,
    ))
}

/// Dedicated background STA worker thread extracting high-DPI icons off `T4`.
pub(super) struct StaIconWorker {
    tx: Option<Sender<IconExtractRequest>>,
    join: Option<JoinHandle<()>>,
}

impl StaIconWorker {
    pub(super) fn spawn(
        bus: Arc<LockFreeShellBus>,
        dock_icon_lookup: Option<DockIconLookupFn>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<IconExtractRequest>();
        let join = thread::Builder::new()
            .name("stage-icon-sta".into())
            .spawn(move || {
                // SAFETY: Dedicated STA worker initialized on entry and paired with `CoUninitialize`.
                let co_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                while let Ok(req) = rx.recv() {
                    if bus.is_shutdown() {
                        break;
                    }
                    let bgra = dock_icon_lookup
                        .as_ref()
                        .and_then(|cb| cb(req.hwnd, &req.app_key))
                        .and_then(|(w, h, rgba)| straight_rgba_to_premul_bgra_128(w, h, &rgba))
                        .filter(|b| b.iter().skip(3).step_by(4).any(|&a| a > 12))
                        .unwrap_or_else(|| extract_icon_128_bgra_funnel(req.hwnd, &req.app_key));
                    bus.post(BusEvent::IconTextureReady {
                        app_key: req.app_key,
                        rgba_mip0_128: bgra,
                    });
                }
                if co_init {
                    unsafe {
                        CoUninitialize();
                    }
                }
            })
            .ok();
        Self { tx: Some(tx), join }
    }

    pub(super) fn request(&self, req: IconExtractRequest) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(req);
        }
    }
}

impl Drop for StaIconWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Pure-Rust helper repairing legacy 24-bit zero-alpha `HICON` buffers using optional 1bpp
/// AND-mask bits and premultiplying RGB by A (`B, G, R, A` layout).
pub fn fix_24bit_alpha_and_premultiply_bgra(
    bgra: &mut [u8],
    mask_bits_1bpp: Option<&[u8]>,
    width: u32,
    height: u32,
) {
    let px_count = (width as usize).saturating_mul(height as usize);
    if bgra.len() < px_count * 4 {
        return;
    }
    let all_alpha_zero = bgra[..px_count * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| p[3] == 0);

    if all_alpha_zero {
        let mask_stride = (width as usize).div_ceil(16) * 2;
        for y in 0..height as usize {
            for x in 0..width as usize {
                let off = (y * width as usize + x) * 4;
                let opaque = if let Some(mask) = mask_bits_1bpp {
                    let byte_idx = y * mask_stride + (x / 8);
                    let bit = 7 - (x % 8);
                    mask.get(byte_idx).is_none_or(|&b| ((b >> bit) & 1) == 0)
                } else {
                    true
                };
                bgra[off + 3] = if opaque { 255 } else { 0 };
                if !opaque {
                    bgra[off] = 0;
                    bgra[off + 1] = 0;
                    bgra[off + 2] = 0;
                }
            }
        }
    }

    for px in bgra[..px_count * 4].as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
        }
    }
}

/// Bilinearly resamples premultiplied BGRA8888 pixels from `(src_w, src_h)` to `(dst_w, dst_h)`.
pub fn resize_premul_bgra_bilinear(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    if src_w == dst_w && src_h == dst_h && src.len() >= dw * dh * 4 {
        return src[..dw * dh * 4].to_vec();
    }
    if src_w == 0 || src_h == 0 || src.len() < (src_w as usize) * (src_h as usize) * 4 {
        return vec![0u8; dw * dh * 4];
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    for dy in 0..dh {
        let fy = ((dy as f32 + 0.5) * (sh as f32 / dh as f32) - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - (y0 as f32);
        for dx in 0..dw {
            let fx = ((dx as f32 + 0.5) * (sw as f32 / dw as f32) - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - (x0 as f32);
            let w00 = (1.0 - tx) * (1.0 - ty);
            let w10 = tx * (1.0 - ty);
            let w01 = (1.0 - tx) * ty;
            let w11 = tx * ty;
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let dst = (dy * dw + dx) * 4;
            for c in 0..4 {
                let v = src[i00 + c] as f32 * w00
                    + src[i10 + c] as f32 * w10
                    + src[i01 + c] as f32 * w01
                    + src[i11 + c] as f32 * w11;
                out[dst + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Converts `shell_win32::IconRgba` (premultiplied RGBA8) into `128x128` premultiplied BGRA8.
pub(super) fn icon_rgba_to_128_bgra(icon: shell_win32::IconRgba) -> Vec<u8> {
    let mut bgra = icon.pixels;
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    resize_premul_bgra_bilinear(&bgra, icon.width, icon.height, STAGE_ICON_SIZE, STAGE_ICON_SIZE)
}

fn extract_icon_128_bgra_funnel(hwnd_raw: isize, app_key: &str) -> Vec<u8> {
    let hwnd = HWND(hwnd_raw as *mut c_void);

    // Tier 1: AUMID via `SHGetPropertyStoreForWindow` (including `ApplicationFrameWindow` child).
    if let Some(aumid) = query_window_aumid_with_uwp_child(hwnd) {
        if let Some(icon) = extract_uwp_unplated_icon(&aumid, STAGE_ICON_SIZE) {
            return icon_rgba_to_128_bgra(icon);
        }
        if let Ok(icon) = extract_icon_from_apps_folder(&aumid, STAGE_ICON_SIZE) {
            return icon_rgba_to_128_bgra(icon);
        }
    }
    if app_key.contains('!')
        && let Ok(icon) = extract_icon_from_apps_folder(app_key, STAGE_ICON_SIZE)
    {
        return icon_rgba_to_128_bgra(icon);
    }

    // Tier 2: Target process EXE path -> `IShellItemImageFactory` (`shell_win32::extract_icon_from_path`).
    if let Some(exe) = query_hwnd_exe_path(hwnd)
        && let Ok(icon) = extract_icon_from_path(Path::new(&exe), STAGE_ICON_SIZE)
    {
        return icon_rgba_to_128_bgra(icon);
    }

    // Tier 3: Fast non-blocking `WM_GETICON` (<=40ms) / `InternalGetWindowIcon` / `GCLP_HICON`.
    if let Ok(icon) = extract_icon_from_hwnd(hwnd_raw) {
        return icon_rgba_to_128_bgra(icon);
    }

    default_placeholder_128_bgra()
}

pub(super) fn query_window_aumid_with_uwp_child(hwnd: HWND) -> Option<String> {
    if hwnd.0.is_null() {
        return None;
    }
    if let Some(id) = query_single_hwnd_aumid(hwnd) {
        return Some(id);
    }
    if window_class_name(hwnd) == "ApplicationFrameWindow" {
        struct Search {
            found: Option<String>,
        }
        unsafe extern "system" fn enum_child(child: HWND, lparam: LPARAM) -> BOOL {
            let state = unsafe { &mut *(lparam.0 as *mut Search) };
            if window_class_name(child) == "Windows.UI.Core.CoreWindow"
                && let Some(id) = query_single_hwnd_aumid(child)
            {
                state.found = Some(id);
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut s = Search { found: None };
        unsafe {
            let _ = EnumChildWindows(Some(hwnd), Some(enum_child), LPARAM(&mut s as *mut Search as isize));
        }
        if s.found.is_some() {
            return s.found;
        }
    }
    None
}

fn query_single_hwnd_aumid(hwnd: HWND) -> Option<String> {
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }.ok()?;
    let key: PROPERTYKEY = PKEY_AppUserModel_ID;
    let pv = unsafe { store.GetValue(&key) }.ok()?;
    let s = pv.to_string();
    let trimmed = s.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

pub(super) fn query_hwnd_exe_path(hwnd: HWND) -> Option<String> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    let proc_handle: OwnedHandle =
        OwnedHandle::open_process(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            proc_handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    if path.is_empty() { None } else { Some(path) }
}

pub(super) fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn default_placeholder_128_bgra() -> Vec<u8> {
    let s = STAGE_ICON_SIZE as usize;
    let mut out = vec![0u8; s * s * 4];
    let half = s as f32 * 0.5;
    let r = 24.0f32;
    for y in 0..s {
        for x in 0..s {
            let fx = x as f32 + 0.5 - half;
            let fy = y as f32 + 0.5 - half;
            let qx = (fx.abs() - (half - 10.0 - r)).max(0.0);
            let qy = (fy.abs() - (half - 10.0 - r)).max(0.0);
            let d = (qx.powi(4) + qy.powi(4)).powf(0.25) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a = (cov * 255.0).round() as u8;
                let b = ((210.0 - y as f32 * 0.4) * cov).round() as u8;
                let g = ((140.0 - y as f32 * 0.25) * cov).round() as u8;
                let red = ((85.0 - y as f32 * 0.15) * cov).round() as u8;
                let off = (y * s + x) * 4;
                out[off] = b;
                out[off + 1] = g;
                out[off + 2] = red;
                out[off + 3] = a;
            }
        }
    }
    out
}
