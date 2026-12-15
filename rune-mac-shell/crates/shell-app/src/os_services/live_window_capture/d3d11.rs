//! D3D11 BGRA device creation, multithread protection, WinRT device wrapping, WGC pool sizing,
//! and staging-texture allocation helpers.

use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::SizeInt32;
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows_core::Interface;

pub(super) fn enable_d3d11_multithread(device: &ID3D11Device) {
    if let Ok(mt10) = device.cast::<ID3D10Multithread>() {
        unsafe {
            let _ = mt10.SetMultithreadProtected(true);
        }
        return;
    }
    if let Ok(mt11) = device.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = mt11.SetMultithreadProtected(true);
        }
        return;
    }
    if let Ok(ctx) = unsafe { device.GetImmediateContext() } {
        if let Ok(mt10) = ctx.cast::<ID3D10Multithread>() {
            unsafe {
                let _ = mt10.SetMultithreadProtected(true);
            }
        } else if let Ok(mt11) = ctx.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt11.SetMultithreadProtected(true);
            }
        }
    }
}

pub(super) fn create_bgra_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
    let mut last_err = String::new();
    for driver_type in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut dev_opt: Option<ID3D11Device> = None;
        let mut ctx_opt: Option<ID3D11DeviceContext> = None;
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev_opt),
                None,
                Some(&mut ctx_opt),
            )
        };
        match res {
            Ok(()) => {
                if let (Some(dev), Some(ctx)) = (dev_opt, ctx_opt) {
                    enable_d3d11_multithread(&dev);
                    return Ok((dev, ctx));
                }
                last_err = "D3D11CreateDevice succeeded with null device/context".to_string();
            }
            Err(e) => {
                last_err = format!("D3D11CreateDevice({driver_type:?}) failed: {e}");
            }
        }
    }
    Err(last_err)
}

/// Creates a multithread-protected BGRA `ID3D11Device` suitable for sharing across
/// `Windows.Graphics.Capture` single-frame thumbnail/preview captures.
pub fn create_shared_wgc_d3d11_device() -> Result<ID3D11Device, String> {
    create_bgra_d3d11_device().map(|(device, _ctx)| device)
}

pub(super) fn wrap_d3d11_as_winrt_device(device: &ID3D11Device) -> Result<IDirect3DDevice, String> {
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|e| format!("ID3D11Device -> IDXGIDevice cast failed: {e}"))?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
        .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))?;
    inspectable
        .cast::<IDirect3DDevice>()
        .map_err(|e| format!("IInspectable -> IDirect3DDevice cast failed: {e}"))
}

pub(super) fn resolve_initial_pool_size(
    item: &GraphicsCaptureItem,
    hwnd: HWND,
) -> Result<SizeInt32, String> {
    if let Ok(sz) = item.Size()
        && sz.Width > 0
        && sz.Height > 0
    {
        return Ok(sz);
    }
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok() {
        let w = rc.right.saturating_sub(rc.left);
        let h = rc.bottom.saturating_sub(rc.top);
        if w > 0 && h > 0 {
            return Ok(SizeInt32 {
                Width: w,
                Height: h,
            });
        }
    }
    Err("target window has empty WGC capture dimensions".to_string())
}

pub(super) fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> Option<ID3D11Texture2D> {
    let mut staging_opt = None;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging_opt)) }.ok()?;
    staging_opt
}
