//! Hardware-accelerated GPU VSync Genie minimize & restore overlay.
//!
//! Uses D3D11 + 4x MSAA + `IDXGISwapChain1` (`CreateSwapChainForComposition`) +
//! `IDCompositionDevice` over an `HTTRANSPARENT | WS_EX_NOREDIRECTIONBITMAP` click-through HWND,
//! paced via `DwmGetCompositionTimingInfo` VBlank steps and immediately releasing GPU buffers
//! (`ResizeBuffers(0, 1, 1)`) when each transition ends.

use std::mem::size_of;
use std::sync::Once;
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BOX, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_INPUT_ELEMENT_DESC,
    D3D11_INPUT_PER_VERTEX_DATA, D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11BlendState,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader,
    ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R32G32_FLOAT,
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    PAINTSTRUCT, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE,
    GetWindowLongPtrW, HMENU, HTTRANSPARENT, HWND_TOPMOST, IsWindow, LWA_ALPHA, MA_NOACTIVATE, MSG,
    PM_REMOVE, PeekMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_DPICHANGED,
    WM_MOUSEACTIVATE, WM_MOVE,
    WINDOW_EX_STYLE, WM_NCHITTEST, WM_PAINT, WM_SIZE, WM_WINDOWPOSCHANGED, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{Interface, PCSTR, s, w};

use crate::{CompositorError, Result};

/// Strip row subdivision count (`128` rows keep diagonal shear & curved funnels sub-pixel smooth).
pub const GENIE_MESH_ROWS: usize = 128;

const SWAPCHAIN_FORMAT: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT =
    DXGI_FORMAT_B8G8R8A8_UNORM;
const MSAA_SAMPLES: u32 = 4;
const WIN11_CORNER_DIP: f32 = 8.0;

const GENIE_HLSL: &str = r#"
cbuffer C : register(b0) {
    float2 size;
    float alpha;
    float radius;
    float2 win;
    float sigma;
    float shadow;
    float drop_y;
    float2 pad;
    // 1.0 during the Path B restore hold: live WGC pixels are composited OVER the opaque
    // pre-minimize snapshot (standard premultiplied "over": s.rgb + under * (1 - s.a)), so a
    // ~0.70-alpha HostBackdrop / Acrylic window never shows bare wallpaper through the cover.
    float underlay_mix;
};
struct VSIn {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD;
};
struct PSIn {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD;
};
PSIn vs(VSIn v) {
    PSIn o;
    o.pos = float4(v.pos.x / size.x * 2.0 - 1.0, 1.0 - v.pos.y / size.y * 2.0, 0.0, 1.0);
    o.uv = v.uv;
    return o;
}
Texture2D tex : register(t0);
Texture2D underlay_tex : register(t1);
SamplerState smp : register(s0);
float sd_round_box(float2 p, float2 half_extents, float r) {
    float2 q = abs(p) - half_extents + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
float4 ps(PSIn p) : SV_TARGET {
    float2 px = p.uv * win;
    float2 half_extents = win * 0.5;
    float d = sd_round_box(px - half_extents, half_extents, radius);
    float inside = saturate(0.5 - d / max(fwidth(d), 1e-4));
    float4 s = tex.Sample(smp, saturate(p.uv));
    float3 under = underlay_tex.Sample(smp, saturate(p.uv)).rgb;
    float3 color = s.rgb + under * ((1.0 - s.a) * underlay_mix);
    float sh = 0.0;
    if (shadow > 0.0) {
        float ds = sd_round_box(px - half_extents - float2(0.0, drop_y), half_extents, radius);
        sh = shadow * (0.5 - 0.5 * tanh(0.8 * ds / sigma));
    }
    return float4(color * inside, inside + (1.0 - inside) * sh) * alpha;
}
"#;

/// Screen-pixel rectangle describing a source window or Dock destination icon slot.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GenieRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl GenieRect {
    /// Right edge `x + w` in screen pixels.
    #[inline]
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    /// Bottom edge `y + h` in screen pixels.
    #[inline]
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// Grows symmetrically on every edge by `margin_px`.
    #[inline]
    pub fn grow(&self, margin_px: f64) -> Self {
        let m = margin_px.max(0.0);
        Self {
            x: self.x - m,
            y: self.y - m,
            w: (self.w + 2.0 * m).max(1.0),
            h: (self.h + 2.0 * m).max(1.0),
        }
    }

    /// Bounding union covering both `self` and `other`.
    #[inline]
    pub fn union(&self, other: &Self) -> Self {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self {
            x: left,
            y: top,
            w: (right - left).max(1.0),
            h: (bottom - top).max(1.0),
        }
    }
}

/// DWM visual styling (corner radius & drop-shadow headroom) in screen pixels for the Genie sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenieLook {
    pub w: f32,
    pub h: f32,
    pub margin: f32,
    pub radius: f32,
    pub sigma: f32,
    pub shadow: f32,
    pub drop_y: f32,
}

impl GenieLook {
    /// Crisp square-cornered, shadow-free sheet (used for maximized windows and tests).
    #[inline]
    pub fn flat(w: f64, h: f64) -> Self {
        Self {
            w: w.max(1.0) as f32,
            h: h.max(1.0) as f32,
            margin: 0.0,
            radius: 0.0,
            sigma: 1.0,
            shadow: 0.0,
            drop_y: 0.0,
        }
    }

    /// Computes Win11-matched rounded corners and soft drop shadow parameters for `win`.
    pub fn for_window(win: GenieRect, is_maximized: bool) -> Self {
        if is_maximized {
            return Self::flat(win.w, win.h);
        }
        let rc = RECT {
            left: win.x.round() as i32,
            top: win.y.round() as i32,
            right: win.right().round() as i32,
            bottom: win.bottom().round() as i32,
        };
        let mut scale = 1.0_f32;
        let mut fills_workarea = false;
        unsafe {
            let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
            let mut dx = 0u32;
            let mut dy = 0u32;
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
                scale = dx as f32 / 96.0;
            }
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let w = mi.rcWork;
                fills_workarea = rc.left <= w.left + 1
                    && rc.top <= w.top + 1
                    && rc.right >= w.right - 1
                    && rc.bottom >= w.bottom - 1;
            }
        }
        if fills_workarea {
            return Self::flat(win.w, win.h);
        }
        Self {
            w: win.w.max(1.0) as f32,
            h: win.h.max(1.0) as f32,
            margin: 0.0,
            radius: WIN11_CORNER_DIP * scale,
            sigma: 1.0,
            shadow: 0.0,
            drop_y: 0.0,
        }
    }
}

#[inline]
fn smoothstep(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Computes `GENIE_MESH_ROWS + 1` horizontal strip edges `(left_px, right_px, y_px)` sliding
/// `win` between two stationary cosine S-curve rails into the Dock `icon` throat (`0.0` = open
/// window, `1.0` = absorbed strictly inside `icon`, never collapsing early into a thin vertical
/// stick and never protruding below `icon.bottom()`).
pub fn compute_genie_mesh_rows(
    win: GenieRect,
    icon: GenieRect,
    progress: f64,
) -> Vec<(f64, f64, f64)> {
    let p = progress.clamp(0.0, 1.0);
    let tail_taper = smoothstep((p - 0.60) / 0.40);
    let inset_frac = 0.16 + 0.20 * tail_taper;
    let throat_left = icon.x + icon.w * inset_frac;
    let throat_right = (icon.right() - icon.w * inset_frac).max(throat_left + 1.0);
    let throat_top_y = icon.y + icon.h * 0.46;
    let throat_bot_y = icon.y + icon.h * 0.68;

    let rail_form = smoothstep(p / 0.34);
    let slide_bot = smoothstep(p / 0.38);
    let slide_top = smoothstep((p - 0.18) / 0.82);
    let cur_top = win.y + (throat_top_y - win.y) * slide_top;
    let cur_bot = (win.bottom() + (throat_bot_y - win.bottom()) * slide_bot).max(cur_top + 1.0);

    let span_y = throat_top_y - win.y;

    (0..=GENIE_MESH_ROWS)
        .map(|i| {
            let v = i as f64 / GENIE_MESH_ROWS as f64;
            let y = cur_top + (cur_bot - cur_top) * v;
            let u_y = if span_y > 1.0 {
                ((y - win.y) / span_y).clamp(0.0, 1.0)
            } else {
                (v * (1.0 - p) + p).clamp(0.0, 1.0)
            };
            let u_warped = u_y.powf(1.35);
            let s_curve = 0.5 - 0.5 * (std::f64::consts::PI * u_warped).cos();
            let blend = (rail_form * s_curve).clamp(0.0, 1.0);
            let left = win.x + (throat_left - win.x) * blend;
            let right = win.right() + (throat_right - win.right()) * blend;
            (left, right, y)
        })
        .collect()
}

/// Synthesizes an opaque dark-translucent placeholder BGRA card texture centered with an
/// optional straight-RGBA app icon for cold-start or uncached Genie restore/unhide transitions.
pub fn synthesize_genie_placeholder_bgra(
    win_w: u32,
    win_h: u32,
    icon_rgba: Option<(u32, u32, &[u8])>,
) -> (u32, u32, Vec<u8>) {
    let (w, h) = if win_w == 0 || win_h == 0 {
        (320u32, 220u32)
    } else {
        let mut tw = win_w;
        let mut th = win_h;
        if tw > 640 || th > 480 {
            let sx = 640.0 / f64::from(tw);
            let sy = 480.0 / f64::from(th);
            let scale = sx.min(sy);
            tw = (f64::from(tw) * scale).round() as u32;
            th = (f64::from(th) * scale).round() as u32;
        }
        (tw.clamp(128, 640), th.clamp(96, 480))
    };

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    let title_h = (h / 9).clamp(18, 28);
    for y in 0..h {
        let t = f32::from(y as u16) / f32::from(h.max(1) as u16);
        let (r, g, b) = if y < title_h {
            (40u8, 42u8, 49u8)
        } else {
            let r = (29.0 - t * 9.0).round().clamp(16.0, 40.0) as u8;
            let g = (30.0 - t * 9.0).round().clamp(17.0, 42.0) as u8;
            let b = (36.0 - t * 9.0).round().clamp(21.0, 48.0) as u8;
            (r, g, b)
        };
        for x in 0..w {
            let is_border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let idx = (y as usize * w as usize + x as usize) * 4;
            if is_border {
                bgra[idx] = 66;
                bgra[idx + 1] = 60;
                bgra[idx + 2] = 56;
            } else {
                bgra[idx] = b;
                bgra[idx + 1] = g;
                bgra[idx + 2] = r;
            }
            bgra[idx + 3] = 255;
        }
    }

    if let Some((iw, ih, rgba)) = icon_rgba
        && iw > 0
        && ih > 0
        && rgba.len() >= (iw as usize).saturating_mul(ih as usize).saturating_mul(4)
    {
        let side = (w.min(h) / 3).clamp(32, 96);
        let left = (w - side) / 2;
        let top = (h - side) / 2;
        for dy in 0..side {
            let sy = ((dy as u64 * ih as u64) / side as u64) as usize;
            let dst_y = (top + dy) as usize;
            for dx in 0..side {
                let sx = ((dx as u64 * iw as u64) / side as u64) as usize;
                let s_idx = (sy * iw as usize + sx) * 4;
                let sa = f32::from(rgba[s_idx + 3]) / 255.0;
                if sa <= 0.0 {
                    continue;
                }
                let inv = 1.0 - sa;
                let d_idx = (dst_y * w as usize + (left + dx) as usize) * 4;
                let db = f32::from(bgra[d_idx]);
                let dg = f32::from(bgra[d_idx + 1]);
                let dr = f32::from(bgra[d_idx + 2]);
                bgra[d_idx] = (f32::from(rgba[s_idx + 2]) * sa + db * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 1] = (f32::from(rgba[s_idx + 1]) * sa + dg * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 2] = (f32::from(rgba[s_idx]) * sa + dr * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[d_idx + 3] = 255;
            }
        }
    }

    (w, h, bgra)
}

/// Returns `(next_vblank_sec, refresh_period_sec)` on the Win32 QPC clock from DWM composition timing.
pub fn query_next_vblank_s() -> Option<(f64, f64)> {
    unsafe {
        let mut ti = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        DwmGetCompositionTimingInfo(HWND::default(), &mut ti).ok()?;
        let (mut now, mut freq) = (0i64, 0i64);
        QueryPerformanceCounter(&mut now).ok()?;
        QueryPerformanceFrequency(&mut freq).ok()?;
        let vb = ti.qpcVBlank as f64;
        let per = ti.qpcRefreshPeriod as f64;
        if per <= 0.0 || freq <= 0 || vb <= 0.0 {
            return None;
        }
        let k = ((now as f64 - vb) / per).floor().max(0.0);
        let f = freq as f64;
        Some(((vb + (k + 1.0) * per) / f, per / f))
    }
}

/// Maps wall-clock elapsed time `elapsed_s` over `total_s` into `[0.0, 1.0]` for Genie
/// animations so variable-refresh or Panel Self-Refresh displays never accelerate progress.
pub fn compute_genie_wall_progress(elapsed_s: f64, total_s: f64) -> f64 {
    if !elapsed_s.is_finite() || !total_s.is_finite() || total_s <= 0.0 {
        return 1.0;
    }
    (elapsed_s / total_s).clamp(0.0, 1.0)
}

fn pace_genie_frame(last_present: &mut std::time::Instant) {
    let min_step_s = if let Some((vb, per)) = query_next_vblank_s() {
        wait_next_vblank(vb, per);
        per.clamp(1.0 / 240.0, 1.0 / 30.0)
    } else {
        std::thread::sleep(Duration::from_millis(8));
        1.0 / 120.0
    };
    let elapsed = last_present.elapsed().as_secs_f64();
    if elapsed < min_step_s {
        std::thread::sleep(Duration::from_secs_f64(min_step_s - elapsed));
    }
    *last_present = std::time::Instant::now();
}

/// Sleeps coarsely and briefly yields up to `target_s` on the QPC clock (capped to 2x refresh period).
pub fn wait_next_vblank(target_s: f64, period_s: f64) {
    let mut freq = 0i64;
    if unsafe { QueryPerformanceFrequency(&mut freq) }.is_err() || freq <= 0 {
        std::thread::sleep(Duration::from_millis(8));
        return;
    }
    let f = freq as f64;
    let max_wait = period_s.clamp(0.002, 0.034) * 2.0;
    loop {
        let mut now = 0i64;
        if unsafe { QueryPerformanceCounter(&mut now) }.is_err() {
            break;
        }
        let now_s = now as f64 / f;
        let rem = target_s - now_s;
        if rem <= 0.0004 || rem > max_wait {
            break;
        }
        if rem > 0.0025 {
            std::thread::sleep(Duration::from_secs_f64((rem - 0.0015).max(0.001)));
        } else {
            std::thread::yield_now();
        }
    }
}

unsafe extern "system" fn genie_overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            // SAFETY: Validate the update region (suppressing `WM_ERASEBKGND`) and pair
            // `BeginPaint`/`EndPaint` to clear Windows' internal `QS_PAINT` flag on hidden /
            // `WS_EX_NOREDIRECTIONBITMAP` overlays so `PeekMessageW` never spins at 100% CPU.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DPICHANGED | WM_WINDOWPOSCHANGED | WM_SIZE | WM_MOVE
            if crate::hit_test::is_repositioning_hwnd(hwnd.0 as isize) =>
        {
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn ensure_genie_window_class(hinst: HINSTANCE) {
    static CLASS_ONCE: Once = Once::new();
    CLASS_ONCE.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(genie_overlay_wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("RuneMacShellGenieGpu"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
    });
}

fn compile_hlsl(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code = None;
    let mut err = None;
    unsafe {
        D3DCompile(
            GENIE_HLSL.as_ptr().cast(),
            GENIE_HLSL.len(),
            None,
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut err),
        )
    }
    .map_err(|e| {
        let msg = err
            .and_then(|blob| unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast(),
                    blob.GetBufferSize(),
                ))
                .ok()
                .map(str::to_string)
            })
            .unwrap_or_else(|| e.to_string());
        CompositorError::win32("D3DCompile(genie)", msg)
    })?;
    let blob = code.ok_or_else(|| CompositorError::win32("D3DCompile(genie)", "null bytecode"))?;
    Ok(unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    })
}

/// Phase of the Path B zero-flash restore overlap hold state machine ([`HandoffHoldFsm`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffPhase {
    /// Expanding/animating toward `t = 1.0`.
    Animating,
    /// Holding full `opacity == 1.0` cover at `t = 1.0` after `SC_RESTORE` for at least
    /// `min_cover_ms` (`300 ms`, the Win11 DWM acrylic re-attach gap) AND until WGC delivers a
    /// **brand-new** visible frame (`frame_seq > pre_restore_frame_seq`) that a subsequent
    /// `DwmFlush()` has composed — or `effective_max_hold_ms()` is reached.
    Holding,
    /// Smoothly fading overlay opacity `1.0 -> 0.0` across `dissolve_frames` VBlanks.
    Dissolving,
    /// Handoff finished (`opacity == 0.0`); caller may hide the overlay HWND.
    Complete,
}

/// Win11 DWM needs roughly `267 ms` to re-attach a `HostBackdrop` / Acrylic brush after a
/// window leaves `IsIconic`: the first restored frame is already crisp (WGC `FrameArrived` fires
/// at `~30 ms`) but the window itself is still `~0.70` alpha, so retiring the Genie cover before
/// this deadline exposes the bare wallpaper. The hold therefore never ends before this cover.
pub const HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS: u32 = 300;

/// Configuration for Path B restore zero-flash overlap hold ([`HandoffHoldFsm`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoffHoldConfig {
    /// **Minimum** wall-clock duration in milliseconds to keep `opacity == 1.0` cover after
    /// `SC_RESTORE`, regardless of how early a brand-new WGC frame arrives. Defaults to
    /// [`HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS`] (`300 ms`), spanning the Win11 DWM `~267 ms`
    /// `HostBackdrop` / Acrylic re-attach gap with margin.
    pub min_cover_ms: u32,
    /// **Maximum** wall-clock duration in milliseconds to hold `opacity == 1.0` cover when no
    /// brand-new WGC frame ever proves the restored window has painted (silent GDI / headless
    /// window). Must be `>= min_cover_ms`; defaults to `450`.
    pub max_hold_ms: u32,
    /// Number of frames used to linearly dissolve opacity from `1.0 -> 0.0` (default: `2`, ~32ms).
    pub dissolve_frames: u32,
}

impl Default for HandoffHoldConfig {
    fn default() -> Self {
        Self {
            min_cover_ms: HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS,
            max_hold_ms: 450,
            dissolve_frames: 2,
        }
    }
}

impl HandoffHoldConfig {
    /// Effective release deadline: `max(min_cover_ms, max_hold_ms)` so a mis-ordered custom
    /// config can never cut the acrylic cover short.
    #[inline]
    pub fn effective_max_hold_ms(&self) -> u32 {
        self.max_hold_ms.max(self.min_cover_ms)
    }
}

/// Why a [`HandoffHoldFsm`] left [`HandoffPhase::Holding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffReleaseReason {
    /// Never released (still holding or never began holding).
    None,
    /// A brand-new WGC frame arrived **and** a subsequent `DwmFlush()` composed it, so the real
    /// window is proven solid underneath the overlay.
    FreshFrameComposed,
    /// `max_hold_ms` elapsed without any brand-new WGC frame (silent GDI / headless window).
    MaxHoldElapsed,
}

/// Deterministic, unit-testable state machine governing Path B zero-flash overlap hold & dissolve.
///
/// Guarantees that at `t = 1.0` when `SC_RESTORE` fires, the Genie overlay stays opaque
/// (`opacity == 1.0`, `phase == HandoffPhase::Holding`) for **at least** `min_cover_ms`
/// (`300 ms`, spanning the Win11 DWM `HostBackdrop` / Acrylic re-attach gap) **and** until the
/// restoring target window has painted a brand-new live frame composed by DWM — i.e. the release
/// instant is `max(first fresh WGC frame composed, min_cover_ms)`. Only then does it dissolve
/// smoothly across `dissolve_frames`.
///
/// **Real-window-ready gate (WGC frame delta + DWM composition commit + acrylic cover):**
/// - `FreshFrameComposed` requires `fresh_frame_latched && dwm_flushed && elapsed_ms >= min_cover_ms`.
///   An early frame at `t = 30 ms` (Argus-admin) therefore still holds full opacity until `300 ms`.
/// - `MaxHoldElapsed` fires at `effective_max_hold_ms()` when no brand-new frame ever arrives.
/// - Historical frames already sitting in the WGC frame pool (`frame_seq <=
///   pre_restore_frame_seq`) MUST be filtered by the probe and never reach this FSM as `true`.
/// - A bare `DwmFlush()` count is **never** a release trigger: a restored GPU swap-chain window
///   (elevated GPUI / Chromium / WPF) is still transparent for several VBlanks after leaving
///   `IsIconic`, so only a brand-new frame proves the real window painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandoffHoldFsm {
    config: HandoffHoldConfig,
    phase: HandoffPhase,
    opacity: f32,
    flush_count: u32,
    elapsed_ms: u32,
    dissolve_step: u32,
    fresh_frame_latched: bool,
    release_reason: HandoffReleaseReason,
}

impl HandoffHoldFsm {
    /// Constructs a new FSM starting in [`HandoffPhase::Animating`] with `opacity = 1.0`.
    #[inline]
    pub fn new(config: HandoffHoldConfig) -> Self {
        Self {
            config,
            phase: HandoffPhase::Animating,
            opacity: 1.0,
            flush_count: 0,
            elapsed_ms: 0,
            dissolve_step: 0,
            fresh_frame_latched: false,
            release_reason: HandoffReleaseReason::None,
        }
    }

    /// Returns the configuration backing this state machine.
    #[inline]
    pub fn config(&self) -> HandoffHoldConfig {
        self.config
    }

    /// Transitions into [`HandoffPhase::Holding`] at `t = 1.0` when `SC_RESTORE` is triggered,
    /// pinning `opacity = 1.0` and resetting hold/dissolve counters.
    #[inline]
    pub fn begin_hold(&mut self) {
        self.phase = HandoffPhase::Holding;
        self.opacity = 1.0;
        self.flush_count = 0;
        self.elapsed_ms = 0;
        self.dissolve_step = 0;
        self.fresh_frame_latched = false;
        self.release_reason = HandoffReleaseReason::None;
    }

    /// Current handoff phase.
    #[inline]
    pub fn phase(&self) -> HandoffPhase {
        self.phase
    }

    /// Current overlay opacity (`1.0` on `begin_hold()` and throughout [`HandoffPhase::Holding`]).
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Count of completed `DwmFlush()` ticks observed since [`Self::begin_hold`]. Diagnostic
    /// only: it never releases the hold on its own.
    #[inline]
    pub fn flush_count(&self) -> u32 {
        self.flush_count
    }

    /// Elapsed milliseconds recorded on the latest [`Self::on_hold_tick`].
    #[inline]
    pub fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }

    /// `true` once at least one brand-new WGC frame (`frame_seq > pre_restore_frame_seq`) has
    /// been observed since [`Self::begin_hold`].
    #[inline]
    pub fn fresh_frame_latched(&self) -> bool {
        self.fresh_frame_latched
    }

    /// `true` when the mandatory Win11 DWM acrylic cover window has fully elapsed.
    #[inline]
    pub fn min_cover_elapsed(&self) -> bool {
        self.elapsed_ms >= self.config.min_cover_ms
    }

    /// Pure release predicate shared by [`Self::on_hold_tick`] and unit tests:
    /// `max(fresh frame composed, min_cover_ms)`, capped by `effective_max_hold_ms()`.
    #[inline]
    pub fn release_reason_for(
        &self,
        fresh_frame_latched: bool,
        dwm_flushed: bool,
        elapsed_ms: u32,
    ) -> HandoffReleaseReason {
        if fresh_frame_latched && dwm_flushed && elapsed_ms >= self.config.min_cover_ms {
            HandoffReleaseReason::FreshFrameComposed
        } else if elapsed_ms >= self.config.effective_max_hold_ms() {
            HandoffReleaseReason::MaxHoldElapsed
        } else {
            HandoffReleaseReason::None
        }
    }

    /// Why the hold was (or will be) released; `None` while still holding.
    #[inline]
    pub fn release_reason(&self) -> HandoffReleaseReason {
        self.release_reason
    }

    /// Advances one hold tick while in [`HandoffPhase::Holding`].
    ///
    /// * `wgc_new_frame_arrived` — the probe drained a **brand-new** WGC frame with visible
    ///   content (`frame_seq > pre_restore_frame_seq`). Latched until release.
    /// * `dwm_flushed` — this tick completed a `DwmFlush()` **after** the probe observed the frame.
    /// * `elapsed_ms` — wall-clock milliseconds since `begin_hold()`.
    ///
    /// Keeps `opacity == 1.0` while holding and transitions to [`HandoffPhase::Dissolving`] only
    /// when `(fresh_frame_latched && dwm_flushed && elapsed_ms >= min_cover_ms)` — i.e.
    /// `max(等到首帧新 WGC 帧, 300 ms)` — or when `effective_max_hold_ms()` elapses without any
    /// fresh frame.
    pub fn on_hold_tick(
        &mut self,
        wgc_new_frame_arrived: bool,
        dwm_flushed: bool,
        elapsed_ms: u32,
    ) -> HandoffPhase {
        if self.phase != HandoffPhase::Holding {
            return self.phase;
        }
        if dwm_flushed {
            self.flush_count = self.flush_count.saturating_add(1);
        }
        self.elapsed_ms = elapsed_ms;
        self.opacity = 1.0;
        self.fresh_frame_latched |= wgc_new_frame_arrived;

        self.release_reason =
            self.release_reason_for(self.fresh_frame_latched, dwm_flushed, elapsed_ms);
        if self.release_reason == HandoffReleaseReason::None {
            return self.phase;
        }
        self.phase = HandoffPhase::Dissolving;
        self.dissolve_step = 0;
        self.phase
    }

    /// Advances one frame of the linear dissolve fade from `1.0 -> 0.0` across
    /// `config.dissolve_frames`.
    ///
    /// For the default `2` frames:
    /// - Frame 1 returns `(0.5, HandoffPhase::Dissolving)`
    /// - Frame 2 returns `(0.0, HandoffPhase::Complete)`
    pub fn advance_dissolve_frame(&mut self) -> (f32, HandoffPhase) {
        match self.phase {
            HandoffPhase::Complete => {
                self.opacity = 0.0;
                (0.0, HandoffPhase::Complete)
            }
            HandoffPhase::Dissolving => {
                if self.config.dissolve_frames == 0 {
                    self.opacity = 0.0;
                    self.phase = HandoffPhase::Complete;
                    return (0.0, HandoffPhase::Complete);
                }
                self.dissolve_step = self.dissolve_step.saturating_add(1);
                if self.dissolve_step >= self.config.dissolve_frames {
                    self.opacity = 0.0;
                    self.phase = HandoffPhase::Complete;
                } else {
                    let frac = self.dissolve_step as f32 / self.config.dissolve_frames as f32;
                    self.opacity = (1.0 - frac).clamp(0.0, 1.0);
                }
                (self.opacity, self.phase)
            }
            HandoffPhase::Animating | HandoffPhase::Holding => (self.opacity, self.phase),
        }
    }
}

/// Dual-path live-handoff strategy for [`GpuGenieOverlay::play_animation_with_handoff`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenieHandoffStrategy {
    /// Minimize Path A: real window is already cloaked (`LWA_ALPHA = 1`) before `t = 0`.
    /// Polls live WGC texture every VBlank during `t = 0..1.0`. At `t = 1.0`, invokes
    /// `on_end_handoff` (which sends `SC_MINIMIZE` under `MinAnimateSuppressor`, waits
    /// for `IsIconic`, restores `LayeredRestoreToken`, closes WGC), then hides overlay.
    PathAMinimizeAtEnd,
    /// Restore Path A: starts immediately at `t = 0` with cached texture, presents frame 0,
    /// invokes `on_after_frame0` (cloaks `LWA_ALPHA = 1`, restores window out of `IsIconic`
    /// under `MinAnimateSuppressor`, starts WGC live stream), hot-swaps live WGC textures
    /// mid-flight. At `t = 1.0`, renders final frame, invokes `on_end_handoff` (restores
    /// `LayeredRestoreToken` to 255 + original `GWL_EXSTYLE`, calls `SetForegroundWindow`),
    /// calls `DwmFlush()`, then hides overlay.
    PathARestoreCloaked,
    /// Minimize Path B: presents frame 0 with freshest captured frame, waits 1 VBlank,
    /// invokes `on_after_frame0` (minimizes under `MinAnimateSuppressor`), animates to Dock.
    PathBMinimizeImmediate,
    /// Restore Path B (UIPI / `UpdateLayeredWindow` zero-flash Overlap Hold):
    /// Keeps Genie overlay `HWND_TOPMOST` (or right under `dock_hwnd` / above target)
    /// expanding to `t = 1.0` covering target rect 100% with `opacity == 1.0`.
    /// Never hides immediately at `t = 1.0`: enters [`HandoffHoldFsm`], invokes
    /// `on_end_handoff` (records `pre_restore_frame_seq`, triggers `SC_RESTORE` under
    /// `MinAnimateSuppressor` + attaches WGC probe) while holding `opacity == 1.0` and
    /// `HWND_TOPMOST`; each tick probes `poll_handoff_ready` **first** and then `DwmFlush()` so a
    /// brand-new WGC frame is guaranteed to be composed by DWM before the overlay fades. The
    /// hold ends only on a brand-new frame + `DwmFlush()` **and** `>= min_cover_ms` (`300 ms`,
    /// spanning the Win11 DWM `HostBackdrop` / Acrylic re-attach gap), or at
    /// `effective_max_hold_ms()` — never on a bare flush count — then renders `dissolve_frames`
    /// (2 frames, ~32ms) linearly fading `opacity` from `1.0 -> 0.0`, and hides overlay. While
    /// holding, live WGC frames are composited over an opaque underlay (the pre-minimize
    /// snapshot) so a `~0.70`-alpha acrylic window never shows bare wallpaper through the cover.
    PathBRestoreOverlapHold(HandoffHoldConfig),
}

impl GenieHandoffStrategy {
    /// Returns `true` for restore/unhide strategies (expanding from Dock icon out to `win`).
    #[inline]
    pub const fn is_reverse(self) -> bool {
        matches!(
            self,
            Self::PathARestoreCloaked | Self::PathBRestoreOverlapHold(_)
        )
    }
}

/// Live GPU texture frame returned by `GenieAnimationCallbacks::on_poll_live_frame`.
pub struct LiveTextureUpdate {
    /// Source D3D11 texture on the Genie overlay's [`ID3D11Device`] (e.g., from WGC).
    pub texture: ID3D11Texture2D,
    /// Optional `(x, y, width, height)` visible crop rect stripping Win11 invisible resize borders.
    pub crop: Option<(u32, u32, u32, u32)>,
}

/// One-shot handoff callback receiving the Genie overlay's D3D11 device.
pub type GenieHandoffCallback<'a> = Box<dyn FnOnce(&ID3D11Device) + 'a>;

/// Per-frame live WGC GPU texture polling callback.
pub type GenieLiveFramePoll<'a> =
    &'a mut dyn FnMut(&ID3D11Device, &ID3D11DeviceContext) -> Option<LiveTextureUpdate>;

/// Per-`DwmFlush` readiness probe callback used during Path B overlap hold.
pub type GenieHandoffReadyPoll<'a> =
    &'a mut dyn FnMut(&ID3D11Device, &ID3D11DeviceContext) -> bool;

/// Callback bundle driving per-VBlank live WGC texture hot-swaps and OS window handoffs.
#[derive(Default)]
pub struct GenieAnimationCallbacks<'a> {
    /// Invoked right after Frame 0 is presented & committed (after 1 VBlank/DWM flush for
    /// [`GenieHandoffStrategy::PathBMinimizeImmediate`]). Receives `&ID3D11Device` so callers can
    /// start zero-copy `LiveWindowCapture` on the exact Genie D3D11 device.
    pub on_after_frame0: Option<GenieHandoffCallback<'a>>,
    /// Polled on every frame to hot-swap a newly arrived live WGC GPU texture into the Genie sheet.
    pub on_poll_live_frame: Option<GenieLiveFramePoll<'a>>,
    /// Invoked at `t = 1.0` after the final frame is presented to complete the OS handoff.
    pub on_end_handoff: Option<GenieHandoffCallback<'a>>,
    /// Polled during [`GenieHandoffStrategy::PathBRestoreOverlapHold`] hold ticks to detect when
    /// WGC has received a **brand-new** (`frame_seq > pre_restore_frame_seq`) non-empty visible
    /// frame from the restored target window. Historical frames already parked in the WGC frame
    /// pool before the restore MUST return `false`: they do not prove the real window painted.
    pub poll_handoff_ready: Option<GenieHandoffReadyPoll<'a>>,
}

/// Per-VBlank instruction returned by [`GenieSessionController::tick`] for a reversible session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GenieSessionStep {
    /// Advance the sheet to normalized progress `u` (`0.0` = full window, `1.0` = Dock slot).
    Render { u: f32, opacity: f32 },
    /// Hold the full-window (`u = 0`) opaque cover at `opacity` over the live underlay for one tick.
    Hold { opacity: f32 },
    /// Session complete: hide the overlay and release GPU buffers.
    Finish,
}

/// Timing facts handed to [`GenieSessionController::tick`] each VBlank.
#[derive(Debug, Clone, Copy)]
pub struct GenieSessionFrame {
    pub now: std::time::Instant,
    /// Whether the previous tick's `DwmFlush()` composed (false before the first hold flush).
    pub dwm_flushed: bool,
}

/// Reversible Genie session driver: the compositor owns pacing, presentation and the overlay
/// lifetime while the controller owns the normalized progress scalar `u`, live texture
/// hot-swaps and every Win32 side effect (exactly-once, generation-tagged).
pub trait GenieSessionController {
    /// Normalized progress rendered as Frame 0 (`0.0` = full window, `1.0` = Dock slot).
    fn initial_u(&self) -> f32;
    /// `true` when the real window must be hidden only after Frame 0 has been on screen for one
    /// VBlank (Path B minimize).
    fn waits_vblank_after_frame0(&self) -> bool {
        false
    }
    /// Invoked right after Frame 0 is presented & committed (plus one VBlank when requested).
    fn on_after_frame0(&mut self, dev: &ID3D11Device);
    /// Polled every frame for a live WGC texture hot-swap into the sheet.
    fn poll_live_frame(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate>;
    /// Per-VBlank controller tick: integrate the FSM, run Win32 commits, decide the next step.
    fn tick(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        frame: GenieSessionFrame,
    ) -> GenieSessionStep;
    /// Optional live Dock slot rect (the fisheye-magnified slot may have moved since Frame 0).
    fn dock_slot(&self) -> Option<GenieRect> {
        None
    }
}

/// Clamps an optional `(x, y, w, h)` crop rect safely inside `(src_w, src_h)` for
/// `CopySubresourceRegion`, returning `None` if the source or resulting box is empty/out-of-bounds.
fn resolve_texture_crop(
    src_w: u32,
    src_h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Option<(u32, u32, u32, u32)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    match crop {
        None => Some((0, 0, src_w, src_h)),
        Some((x, y, w, h)) => {
            if w == 0 || h == 0 || x >= src_w || y >= src_h {
                return None;
            }
            let cw = w.min(src_w - x);
            let ch = h.min(src_h - y);
            if cw == 0 || ch == 0 {
                None
            } else {
                Some((x, y, cw, ch))
            }
        }
    }
}

fn resolve_overlay_z_after(insert_after_hwnd: isize) -> HWND {
    if insert_after_hwnd != 0 {
        let candidate = HWND(insert_after_hwnd as *mut _);
        let is_topmost = unsafe {
            IsWindow(Some(candidate)).as_bool()
                && (GetWindowLongPtrW(candidate, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0
        };
        if is_topmost {
            candidate
        } else {
            HWND_TOPMOST
        }
    } else {
        HWND_TOPMOST
    }
}

fn wait_dwm_flush_or_vblank(last_present: &mut std::time::Instant) -> bool {
    if unsafe { DwmFlush() }.is_ok() {
        *last_present = std::time::Instant::now();
        true
    } else {
        pace_genie_frame(last_present);
        false
    }
}

struct GenieTexture {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
}

/// Extended window styles of the Genie overlay HWND — the click-through / never-activate contract
/// that lets the user interact with the real (restored) window the instant the Genie reaches
/// `t = 1.0`, even while the opaque acrylic cover is still held for `300 ms`:
/// - `WS_EX_LAYERED` + `WS_EX_TRANSPARENT`: every mouse click / wheel passes straight through
///   to the window underneath (zero interaction blocking during `HandoffHold`);
/// - `WS_EX_NOACTIVATE`: the cover never steals foreground focus from the restored window;
/// - `WS_EX_TOOLWINDOW` + `WS_EX_TOPMOST`: no taskbar button, always above the target;
/// - `WS_EX_NOREDIRECTIONBITMAP`: DirectComposition swapchain presentation.
pub const GENIE_OVERLAY_EX_STYLE_BITS: u32 = WS_EX_NOREDIRECTIONBITMAP.0
    | WS_EX_LAYERED.0
    | WS_EX_TRANSPARENT.0
    | WS_EX_TOOLWINDOW.0
    | WS_EX_TOPMOST.0
    | WS_EX_NOACTIVATE.0;

/// [`GENIE_OVERLAY_EX_STYLE_BITS`] as a typed `WINDOW_EX_STYLE` for `CreateWindowExW`.
#[inline]
pub fn genie_overlay_ex_style() -> WINDOW_EX_STYLE {
    WINDOW_EX_STYLE(GENIE_OVERLAY_EX_STYLE_BITS)
}

/// Hardware-accelerated D3D11 + DirectComposition GPU overlay rendering Genie window minimization
/// and restoration, with 4x MSAA, Win11 rounded-corner SDF shadow, and explicit VRAM release.
pub struct GpuGenieOverlay {
    hwnd: HWND,
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain1,
    _dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    vbuf: ID3D11Buffer,
    cbuf: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    blend: ID3D11BlendState,
    size: (u32, u32),
    msaa: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
    active_texture: Option<GenieTexture>,
    /// Opaque underlay (the pre-minimize snapshot) used only during the Path B restore hold so
    /// live WGC frames with `alpha < 1.0` (Win11 HostBackdrop / Acrylic re-attach gap) are
    /// composited over solid pixels instead of bare wallpaper.
    underlay_texture: Option<GenieTexture>,
    live_underlay_enabled: bool,
}

impl GpuGenieOverlay {
    /// Creates a lazy, click-through D3D11 + DirectComposition Genie overlay window on the
    /// calling STA worker thread (starts `SW_HIDE` with `1x1` minimum buffers).
    pub fn new() -> Result<Self> {
        let hinst_mod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| CompositorError::win32("GetModuleHandleW", e.to_string()))?;
        let hinst: HINSTANCE = hinst_mod.into();
        ensure_genie_window_class(hinst);

        let hwnd = unsafe {
            CreateWindowExW(
                genie_overlay_ex_style(),
                w!("RuneMacShellGenieGpu"),
                w!("Rune Genie Overlay"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(HWND::default()),
                Some(HMENU::default()),
                Some(hinst),
                None,
            )
        }
        .map_err(|e| CompositorError::win32("CreateWindowExW(Genie)", e.to_string()))?;

        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }

        match unsafe { Self::build(hwnd) } {
            Ok(overlay) => Ok(overlay),
            Err(err) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(err)
            }
        }
    }

    unsafe fn build(hwnd: HWND) -> Result<Self> {
        let mut dev_opt: Option<ID3D11Device> = None;
        let mut ctx_opt: Option<ID3D11DeviceContext> = None;
        let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev_opt),
                None,
                Some(&mut ctx_opt),
            )
        }
        .map_err(|e| CompositorError::win32("D3D11CreateDevice(Genie)", e.to_string()))?;

        let dev = dev_opt
            .ok_or_else(|| CompositorError::win32("D3D11CreateDevice(Genie)", "null device"))?;
        let ctx = ctx_opt
            .ok_or_else(|| CompositorError::win32("D3D11CreateDevice(Genie)", "null context"))?;

        // Enable D3D11 multithread protection (best-effort) so Windows.Graphics.Capture
        // `Direct3D11CaptureFramePool::CreateFreeThreaded` can safely share this exact device.
        if let Ok(mt) = dev.cast::<ID3D10Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        } else if let Ok(mt) = ctx.cast::<ID3D10Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }

        let dxgi: IDXGIDevice = dev
            .cast()
            .map_err(|e| CompositorError::win32("IDXGIDevice cast", e.to_string()))?;
        let factory: IDXGIFactory2 = unsafe { dxgi.GetAdapter() }
            .and_then(|a| unsafe { a.GetParent() })
            .map_err(|e| CompositorError::win32("IDXGIFactory2", e.to_string()))?;

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 8,
            Height: 8,
            Format: SWAPCHAIN_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        let swap = unsafe { factory.CreateSwapChainForComposition(&dev, &sc_desc, None) }
            .map_err(|e| CompositorError::win32("CreateSwapChainForComposition", e.to_string()))?;

        let dcomp: IDCompositionDevice = unsafe { DCompositionCreateDevice(&dxgi) }
            .map_err(|e| CompositorError::win32("DCompositionCreateDevice", e.to_string()))?;
        let target = unsafe { dcomp.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| CompositorError::win32("CreateTargetForHwnd(Genie)", e.to_string()))?;
        let visual = unsafe { dcomp.CreateVisual() }
            .map_err(|e| CompositorError::win32("CreateVisual(Genie)", e.to_string()))?;
        unsafe { visual.SetContent(&swap) }
            .and_then(|_| unsafe { target.SetRoot(&visual) })
            .and_then(|_| unsafe { dcomp.Commit() })
            .map_err(|e| CompositorError::win32("DCompCommit(Genie)", e.to_string()))?;

        let vs_bytes = compile_hlsl(s!("vs"), s!("vs_4_0"))?;
        let ps_bytes = compile_hlsl(s!("ps"), s!("ps_4_0"))?;

        let mut vs_opt = None;
        let mut ps_opt = None;
        unsafe { dev.CreateVertexShader(&vs_bytes, None, Some(&mut vs_opt)) }
            .map_err(|e| CompositorError::win32("CreateVertexShader", e.to_string()))?;
        unsafe { dev.CreatePixelShader(&ps_bytes, None, Some(&mut ps_opt)) }
            .map_err(|e| CompositorError::win32("CreatePixelShader", e.to_string()))?;

        let elems = [
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: s!("POSITION"),
                Format: DXGI_FORMAT_R32G32_FLOAT,
                AlignedByteOffset: 0,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..Default::default()
            },
            D3D11_INPUT_ELEMENT_DESC {
                SemanticName: s!("TEXCOORD"),
                Format: DXGI_FORMAT_R32G32_FLOAT,
                AlignedByteOffset: 8,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                ..Default::default()
            },
        ];
        let mut layout_opt = None;
        unsafe { dev.CreateInputLayout(&elems, &vs_bytes, Some(&mut layout_opt)) }
            .map_err(|e| CompositorError::win32("CreateInputLayout", e.to_string()))?;

        let mut vbuf_opt = None;
        unsafe {
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (GENIE_MESH_ROWS as u32 + 1) * 2 * 16,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut vbuf_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateVertexBuffer", e.to_string()))?;

        let mut cbuf_opt = None;
        unsafe {
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 48,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cbuf_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateConstantBuffer", e.to_string()))?;

        let mut sampler_opt = None;
        unsafe {
            dev.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateSamplerState", e.to_string()))?;

        let mut raster_opt = None;
        unsafe {
            dev.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    MultisampleEnable: true.into(),
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateRasterizerState", e.to_string()))?;

        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend_opt = None;
        unsafe { dev.CreateBlendState(&blend_desc, Some(&mut blend_opt)) }
            .map_err(|e| CompositorError::win32("CreateBlendState", e.to_string()))?;

        Ok(Self {
            hwnd,
            dev,
            ctx,
            swap,
            _dcomp: dcomp,
            _target: target,
            _visual: visual,
            vs: vs_opt.ok_or_else(|| CompositorError::win32("VertexShader", "missing"))?,
            ps: ps_opt.ok_or_else(|| CompositorError::win32("PixelShader", "missing"))?,
            layout: layout_opt.ok_or_else(|| CompositorError::win32("InputLayout", "missing"))?,
            vbuf: vbuf_opt.ok_or_else(|| CompositorError::win32("VertexBuffer", "missing"))?,
            cbuf: cbuf_opt.ok_or_else(|| CompositorError::win32("ConstantBuffer", "missing"))?,
            sampler: sampler_opt.ok_or_else(|| CompositorError::win32("SamplerState", "missing"))?,
            raster: raster_opt
                .ok_or_else(|| CompositorError::win32("RasterizerState", "missing"))?,
            blend: blend_opt.ok_or_else(|| CompositorError::win32("BlendState", "missing"))?,
            size: (8, 8),
            msaa: None,
            active_texture: None,
            underlay_texture: None,
            live_underlay_enabled: false,
        })
    }

    /// Returns the underlying D3D11 hardware device (with `ID3D10Multithread` protection enabled)
    /// so `Windows.Graphics.Capture` frame pools can bind zero-copy to this exact GPU device.
    #[inline]
    pub fn d3d11_device(&self) -> &ID3D11Device {
        &self.dev
    }

    /// Returns the immediate D3D11 device context backing this Genie overlay.
    #[inline]
    pub fn d3d11_context(&self) -> &ID3D11DeviceContext {
        &self.ctx
    }

    /// Returns the `(width, height)` in pixels of the currently active Genie sheet texture, if any.
    #[inline]
    pub fn active_texture_size(&self) -> Option<(u32, u32)> {
        self.active_texture
            .as_ref()
            .map(|tex| (tex.width, tex.height))
    }

    fn ensure_overlay_z_order(&self, insert_after_hwnd: isize) {
        let z_after = resolve_overlay_z_after(insert_after_hwnd);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(z_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn set_area(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        insert_after_hwnd: isize,
    ) -> Result<()> {
        let width = w.max(8);
        let height = h.max(8);
        unsafe {
            let z_after = resolve_overlay_z_after(insert_after_hwnd);
            SetWindowPos(
                self.hwnd,
                Some(z_after),
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOACTIVATE,
            )
            .map_err(|e| CompositorError::win32("SetWindowPos(Genie)", e.to_string()))?;

            if self.size != (width, height) || self.msaa.is_none() {
                self.ctx.OMSetRenderTargets(None, None);
                self.msaa = None;
                self.swap
                    .ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                    .map_err(|e| CompositorError::win32("ResizeBuffers(Genie)", e.to_string()))?;

                let mut tex_opt = None;
                self.dev
                    .CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: width,
                            Height: height,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: SWAPCHAIN_FORMAT,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: MSAA_SAMPLES,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(&mut tex_opt),
                    )
                    .map_err(|e| CompositorError::win32("CreateTexture2D(MSAA)", e.to_string()))?;
                let tex = tex_opt
                    .ok_or_else(|| CompositorError::win32("CreateTexture2D(MSAA)", "null"))?;
                let mut rtv_opt = None;
                self.dev
                    .CreateRenderTargetView(&tex, None, Some(&mut rtv_opt))
                    .map_err(|e| {
                        CompositorError::win32("CreateRenderTargetView(MSAA)", e.to_string())
                    })?;
                let rtv = rtv_opt
                    .ok_or_else(|| CompositorError::win32("CreateRenderTargetView", "null"))?;
                self.msaa = Some((tex, rtv));
                self.size = (width, height);
                let _ = self._dcomp.Commit();
            }
        }
        self.pump_messages();
        Ok(())
    }

    fn pump_messages(&self) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }

    fn ensure_active_texture(&mut self, w: u32, h: u32) -> Result<()> {
        if w == 0 || h == 0 {
            return Err(CompositorError::win32(
                "GenieTexture",
                "texture width and height must be non-zero",
            ));
        }
        if let Some(existing) = self.active_texture.as_ref()
            && existing.width == w
            && existing.height == h
        {
            return Ok(());
        }

        let mut tex_opt = None;
        unsafe {
            self.dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: SWAPCHAIN_FORMAT,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex_opt),
            )
        }
        .map_err(|e| CompositorError::win32("CreateTexture2D(GenieActive)", e.to_string()))?;
        let tex = tex_opt
            .ok_or_else(|| CompositorError::win32("CreateTexture2D(GenieActive)", "null"))?;

        let mut srv_opt = None;
        unsafe { self.dev.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }
            .map_err(|e| CompositorError::win32("CreateShaderResourceView", e.to_string()))?;
        let srv =
            srv_opt.ok_or_else(|| CompositorError::win32("CreateShaderResourceView", "null"))?;

        self.active_texture = Some(GenieTexture {
            tex,
            srv,
            width: w,
            height: h,
        });
        Ok(())
    }

    /// Zero-flicker GPU-to-GPU texture hot-swap from a live D3D11 surface (e.g., WGC frame) on
    /// this overlay's [`ID3D11Device`].
    ///
    /// Allocates or reuses an internal mipmapped `DXGI_FORMAT_B8G8R8A8_UNORM` texture sized to
    /// the cropped `(w, h)` (recreating ONLY when dimensions change), executes
    /// `CopySubresourceRegion` into mip level 0 at `(0, 0)`, and runs `GenerateMips` so the very
    /// next rendered frame samples the updated live surface seamlessly.
    pub fn update_texture_from_d3d11(
        &mut self,
        src: &ID3D11Texture2D,
        crop: Option<(u32, u32, u32, u32)>,
    ) -> Result<()> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src.GetDesc(&mut src_desc);
        }
        if src_desc.SampleDesc.Count > 1 {
            return Err(CompositorError::win32(
                "update_texture_from_d3d11",
                "multisampled source texture is not supported",
            ));
        }
        let Some((cx, cy, cw, ch)) = resolve_texture_crop(src_desc.Width, src_desc.Height, crop)
        else {
            return Err(CompositorError::win32(
                "update_texture_from_d3d11",
                "crop rect is empty or outside source texture bounds",
            ));
        };

        self.ensure_active_texture(cw, ch)?;
        let active = self
            .active_texture
            .as_ref()
            .ok_or_else(|| CompositorError::win32("GenieTexture", "missing active texture"))?;
        let src_box = D3D11_BOX {
            left: cx,
            top: cy,
            front: 0,
            right: cx + cw,
            bottom: cy + ch,
            back: 1,
        };
        unsafe {
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx
                .CopySubresourceRegion(&active.tex, 0, 0, 0, 0, src, 0, Some(&src_box));
            self.ctx.GenerateMips(&active.srv);
        }
        Ok(())
    }

    /// Uploads a CPU-side `B8G8R8A8` pixel buffer into the active Genie texture, reusing the
    /// underlying mipmapped D3D11 texture when `(w, h)` matches the previous upload.
    pub fn update_texture_bgra(&mut self, bgra: &[u8], w: u32, h: u32) -> Result<()> {
        let required = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| CompositorError::win32("GenieTextureSize", "dimension overflow"))?;
        if w == 0 || h == 0 || bgra.len() < required {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "invalid BGRA snapshot buffer",
            ));
        }

        self.ensure_active_texture(w, h)?;
        let active = self
            .active_texture
            .as_ref()
            .ok_or_else(|| CompositorError::win32("GenieTexture", "missing active texture"))?;
        unsafe {
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx
                .UpdateSubresource(&active.tex, 0, None, bgra.as_ptr().cast(), w * 4, 0);
            self.ctx.GenerateMips(&active.srv);
        }
        Ok(())
    }

    fn draw_active_frame(
        &self,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        let active = self.active_texture.as_ref().ok_or_else(|| {
            CompositorError::win32("GenieDraw", "no active Genie texture uploaded")
        })?;
        let underlay = self
            .live_underlay_enabled
            .then(|| self.underlay_texture.as_ref().map(|t| &t.srv))
            .flatten();
        let mix = if underlay.is_some() { 1.0 } else { 0.0 };
        self.draw_frame(&active.srv, underlay, mix, rows, look, origin, alpha)
    }

    /// Pins the current active texture (the pre-minimize snapshot at `t = 1.0`) as the opaque
    /// underlay for the Path B restore hold and vacates the live slot so the first live WGC poll
    /// hot-swaps `active_texture` cleanly. Returns `true` when an underlay is available.
    pub fn begin_live_underlay(&mut self) -> bool {
        if self.underlay_texture.is_none()
            && let Some(snapshot) = self.active_texture.take()
        {
            self.underlay_texture = Some(snapshot);
        }
        self.live_underlay_enabled = self.underlay_texture.is_some();
        self.live_underlay_enabled
    }

    /// Ends the Path B hold: live frames are drawn plain again (underlay texture is retained
    /// until [`Self::release_buffers`]).
    pub fn end_live_underlay(&mut self) {
        self.live_underlay_enabled = false;
    }

    /// `true` while live WGC frames are being composited over the opaque underlay.
    #[inline]
    pub fn live_underlay_active(&self) -> bool {
        self.live_underlay_enabled && self.underlay_texture.is_some()
    }

    /// `true` when a live WGC frame has already been hot-swapped into the sheet.
    #[inline]
    pub fn has_live_texture(&self) -> bool {
        self.active_texture.is_some()
    }

    /// Draws one hold / dissolve frame: the live WGC frame (over the opaque underlay) when one
    /// has arrived, otherwise the underlay snapshot itself at full opacity.
    fn draw_hold_frame(
        &self,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        if self.active_texture.is_some() {
            return self.draw_active_frame(rows, look, origin, alpha);
        }
        if let Some(underlay) = self.underlay_texture.as_ref() {
            return self.draw_frame(&underlay.srv, None, 0.0, rows, look, origin, alpha);
        }
        Err(CompositorError::win32(
            "GenieDraw",
            "no active Genie texture uploaded",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frame(
        &self,
        srv: &ID3D11ShaderResourceView,
        underlay_srv: Option<&ID3D11ShaderResourceView>,
        underlay_mix: f32,
        rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        alpha: f32,
    ) -> Result<()> {
        let Some((msaa_tex, rtv)) = self.msaa.as_ref() else {
            return Ok(());
        };
        if rows.len() < 2 {
            return Ok(());
        }
        let segs = (rows.len() - 1) as f32;
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            self.ctx.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]);
            self.ctx
                .OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.size.0 as f32,
                Height: self.size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.ctx.RSSetState(&self.raster);
            self.ctx.IASetInputLayout(&self.layout);
            self.ctx
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            let stride = 16u32;
            let offset = 0u32;
            self.ctx.IASetVertexBuffers(
                0,
                1,
                Some(&Some(self.vbuf.clone())),
                Some(&stride),
                Some(&offset),
            );
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx
                .VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            self.ctx
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));

            self.ctx
                .Map(&self.cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .map_err(|e| CompositorError::win32("Map(cbuf)", e.to_string()))?;
            *(mapped.pData as *mut [f32; 12]) = [
                self.size.0 as f32,
                self.size.1 as f32,
                alpha.clamp(0.0, 1.0),
                look.radius,
                look.w,
                look.h,
                look.sigma.max(0.01),
                look.shadow,
                look.drop_y,
                0.0,
                0.0,
                underlay_mix.clamp(0.0, 1.0),
            ];
            self.ctx.Unmap(&self.cbuf, 0);

            let mu = look.margin / look.w.max(1.0);
            let mv = look.margin / look.h.max(1.0);
            self.ctx
                .Map(&self.vbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .map_err(|e| CompositorError::win32("Map(vbuf)", e.to_string()))?;
            let verts = std::slice::from_raw_parts_mut(mapped.pData as *mut [f32; 4], rows.len() * 2);
            for (i, &(left, right, y)) in rows.iter().enumerate() {
                let yy = (y - origin.1) as f32;
                let tv = -mv + (1.0 + 2.0 * mv) * (i as f32 / segs);
                verts[i * 2] = [(left - origin.0) as f32, yy, -mu, tv];
                verts[i * 2 + 1] = [(right - origin.0) as f32, yy, 1.0 + mu, tv];
            }
            self.ctx.Unmap(&self.vbuf, 0);

            self.ctx
                .PSSetShaderResources(0, Some(&[Some(srv.clone())]));
            // `t1` must always be bound (an unbound slot samples as 0 in release, but bind the
            // sheet itself when no underlay is active so `underlay_mix == 0` is a true no-op).
            let underlay_binding = underlay_srv.unwrap_or(srv).clone();
            self.ctx
                .PSSetShaderResources(1, Some(&[Some(underlay_binding)]));
            self.ctx.Draw((rows.len() * 2) as u32, 0);

            let back: ID3D11Texture2D = self
                .swap
                .GetBuffer(0)
                .map_err(|e| CompositorError::win32("SwapChain::GetBuffer", e.to_string()))?;
            self.ctx
                .ResolveSubresource(&back, 0, msaa_tex, 0, SWAPCHAIN_FORMAT);
            self.swap
                .Present(0, DXGI_PRESENT(0))
                .ok()
                .map_err(|e| CompositorError::win32("SwapChain::Present", e.to_string()))?;
        }
        Ok(())
    }

    /// Shrinks swapchain back buffers to `1x1` and releases the MSAA target and active sheet
    /// texture after every animation.
    pub fn release_buffers(&mut self) {
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.msaa = None;
            self.active_texture = None;
            self.underlay_texture = None;
            self.live_underlay_enabled = false;
            self.ctx.ClearState();
            self.ctx.Flush();
            if self
                .swap
                .ResizeBuffers(0, 1, 1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .is_ok()
            {
                self.size = (1, 1);
            }
        }
    }

    /// Plays a VSync-paced minimize (`reverse == false`) or restore (`reverse == true`) transition.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation<F>(
        &mut self,
        bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reverse: bool,
        reduce_motion: bool,
        on_handoff: F,
    ) -> Result<()>
    where
        F: FnOnce(),
    {
        self.play_animation_under_hwnd(
            bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reverse,
            reduce_motion,
            0,
            on_handoff,
        )
    }

    /// Plays a VSync-paced Genie transition positioned immediately behind `insert_after_hwnd`
    /// (typically the topmost Dock `HWND`) so the funnel tucks cleanly underneath the Dock capsule
    /// while remaining above all normal desktop windows.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation_under_hwnd<F>(
        &mut self,
        bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reverse: bool,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        on_handoff: F,
    ) -> Result<()>
    where
        F: FnOnce(),
    {
        let (strategy, callbacks) = if reverse {
            (
                GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()),
                GenieAnimationCallbacks {
                    on_end_handoff: Some(Box::new(move |_| on_handoff())),
                    ..Default::default()
                },
            )
        } else {
            (
                GenieHandoffStrategy::PathBMinimizeImmediate,
                GenieAnimationCallbacks {
                    on_after_frame0: Some(Box::new(move |_| on_handoff())),
                    ..Default::default()
                },
            )
        };
        self.play_animation_with_handoff(
            bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reduce_motion,
            insert_after_hwnd,
            strategy,
            callbacks,
        )
    }

    /// Plays a VSync-paced Genie transition using the specified dual-path live-handoff strategy
    /// (Path A cloaked live-WGC minimize/restore or Path B immediate minimize / zero-flash
    /// overlap-hold restore).
    ///
    /// Pass `initial_bgra = &[]` with `tex_w = 0, tex_h = 0` only when a GPU texture was already
    /// uploaded via [`Self::update_texture_from_d3d11`] or is supplied by
    /// `callbacks.on_poll_live_frame` before Frame 0.
    #[allow(clippy::too_many_arguments)]
    pub fn play_animation_with_handoff<'a>(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        strategy: GenieHandoffStrategy,
        callbacks: GenieAnimationCallbacks<'a>,
    ) -> Result<()> {
        let res = self.play_animation_with_handoff_inner(
            initial_bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            duration_ms,
            reduce_motion,
            insert_after_hwnd,
            strategy,
            callbacks,
        );
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = ValidateRect(Some(self.hwnd), None);
        }
        self.release_buffers();
        res
    }

    /// Plays a reversible, interruptible Genie session driven by `controller`.
    ///
    /// Both directions evaluate the single mesh function
    /// [`compute_genie_mesh_rows`]`(win, slot, u)` over the normalized scalar
    /// `u in [0.0, 1.0]` (`0.0` = intact window, `1.0` = inside the Dock slot), so an in-flight
    /// reversal never restarts from either end. The compositor owns VSync pacing, Frame-0
    /// pre-presentation, the Path B opaque hold/underlay and the overlay lifetime; the controller
    /// decides `u`, live texture hot-swaps and every Win32 side effect each tick.
    #[allow(clippy::too_many_arguments)]
    pub fn play_reversible_session(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        controller: &mut dyn GenieSessionController,
    ) -> Result<()> {
        let res = self.play_reversible_session_inner(
            initial_bgra,
            tex_w,
            tex_h,
            win,
            icon,
            look,
            reduce_motion,
            insert_after_hwnd,
            controller,
        );
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = ValidateRect(Some(self.hwnd), None);
        }
        self.release_buffers();
        res
    }

    fn poll_controller_live_frame(&mut self, controller: &mut dyn GenieSessionController) {
        if let Some(update) = controller.poll_live_frame(&self.dev, &self.ctx) {
            let _ = self.update_texture_from_d3d11(&update.texture, update.crop);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn play_reversible_session_inner(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        controller: &mut dyn GenieSessionController,
    ) -> Result<()> {
        let area = win.union(&icon).grow(8.0);
        let ox = area.x.floor() as i32;
        let oy = area.y.floor() as i32;
        let ow = (area.w.ceil().max(0.0) as u32).max(8);
        let oh = (area.h.ceil().max(0.0) as u32).max(8);
        self.set_area(ox, oy, ow, oh, insert_after_hwnd)?;

        if !initial_bgra.is_empty() || tex_w > 0 || tex_h > 0 {
            self.update_texture_bgra(initial_bgra, tex_w, tex_h)?;
        }
        // Pull an already-arrived live WGC texture before Frame 0 when available.
        self.poll_controller_live_frame(controller);
        if self.active_texture.is_none() {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "missing initial BGRA buffer and no active GPU texture",
            ));
        }

        let origin = (f64::from(ox), f64::from(oy));
        let static_rows = reduce_motion.then(|| compute_genie_mesh_rows(win, icon, 0.0));
        let hold_rows = compute_genie_mesh_rows(win, icon, 0.0);

        // Pre-present Frame 0 BEFORE showing the overlay HWND so DWM never flashes an empty surface.
        let u0 = if controller.initial_u().is_finite() {
            controller.initial_u().clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha0 = if reduce_motion {
            1.0 - u0
        } else {
            smoothstep((1.0 - f64::from(u0)) / 0.22) as f32
        };
        let rows0 = static_rows.clone().unwrap_or_else(|| compute_genie_mesh_rows(win, icon, f64::from(u0)));
        self.draw_active_frame(&rows0, look, origin, alpha0)?;
        unsafe {
            let _ = self._dcomp.Commit();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.pump_messages();
        let mut last_present = std::time::Instant::now();

        // Path B minimize: keep the pixel-exact Frame 0 on screen one DWM cycle before the real
        // window vanishes underneath it (zero empty-wallpaper flash).
        if controller.waits_vblank_after_frame0() {
            let _ = wait_dwm_flush_or_vblank(&mut last_present);
        }
        controller.on_after_frame0(&self.dev);

        let mut holding = false;
        let mut dwm_flushed = false;
        let mut last_render_u: Option<f32> = None;
        loop {
            self.pump_messages();
            if holding {
                self.ensure_overlay_z_order(0);
            }
            self.poll_controller_live_frame(controller);
            let now = std::time::Instant::now();
            let step = controller.tick(
                &self.dev,
                &self.ctx,
                GenieSessionFrame { now, dwm_flushed },
            );
            match step {
                GenieSessionStep::Render { u, opacity } => {
                    if holding {
                        self.end_live_underlay();
                        holding = false;
                    }
                    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
                    last_render_u = Some(u);
                    let opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
                    if let Some(rows) = static_rows.as_ref() {
                        // Reduce Motion: static full-size sheet, pure opacity fade (<= 80 ms).
                        self.draw_active_frame(rows, look, origin, (1.0 - u) * opacity)?;
                    } else {
                        let slot = controller.dock_slot().unwrap_or(icon);
                        let rows = compute_genie_mesh_rows(win, slot, f64::from(u));
                        let tail_alpha = smoothstep((1.0 - f64::from(u)) / 0.22) as f32 * opacity;
                        let mut frame_look = look;
                        frame_look.radius =
                            look.radius + (look.radius.max(12.0) - look.radius) * u;
                        self.draw_active_frame(&rows, frame_look, origin, tail_alpha)?;
                    }
                    let _ = unsafe { self._dcomp.Commit() };
                    pace_genie_frame(&mut last_present);
                    dwm_flushed = false;
                }
                GenieSessionStep::Hold { opacity } => {
                    last_render_u = Some(0.0);
                    if !holding {
                        // The snapshot becomes the opaque underlay; live frames composite over it.
                        self.begin_live_underlay();
                        self.ensure_overlay_z_order(0);
                        holding = true;
                    }
                    let opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
                    if let Some(rows) = static_rows.as_ref() {
                        self.draw_active_frame(rows, look, origin, opacity)?;
                    } else {
                        self.draw_hold_frame(&hold_rows, look, origin, opacity)?;
                    }
                    let _ = unsafe { self._dcomp.Commit() };
                    // Flush AFTER the frame is committed so the next tick sees it composed.
                    dwm_flushed = wait_dwm_flush_or_vblank(&mut last_present);
                }
                GenieSessionStep::Finish => {
                    if holding {
                        self.end_live_underlay();
                    }
                    break;
                }
            }
        }
        // Path A restores (uncloak at u = 0) hand off underneath a full-size opaque sheet: wait
        // for DWM to composite the uncloaked real window BEFORE the overlay is hidden.
        if last_render_u.is_some_and(|u| u <= 0.5) {
            let _ = unsafe { DwmFlush() };
        }
        Ok(())
    }

    fn poll_and_apply_live_frame(&mut self, callbacks: &mut GenieAnimationCallbacks<'_>) {
        if let Some(poll) = callbacks.on_poll_live_frame.as_deref_mut()
            && let Some(update) = poll(&self.dev, &self.ctx)
        {
            let _ = self.update_texture_from_d3d11(&update.texture, update.crop);
        }
    }

    fn finish_end_handoff(
        &mut self,
        strategy: GenieHandoffStrategy,
        final_rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        callbacks: &mut GenieAnimationCallbacks<'_>,
        last_present: &mut std::time::Instant,
    ) -> Result<()> {
        let _ = unsafe { self._dcomp.Commit() };
        match strategy {
            GenieHandoffStrategy::PathAMinimizeAtEnd
            | GenieHandoffStrategy::PathBMinimizeImmediate => {
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                Ok(())
            }
            GenieHandoffStrategy::PathARestoreCloaked => {
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                // Wait for DWM to composite the uncloaked real window at opacity 255 BEFORE hiding
                // the Genie overlay so the transition is pixel-exact with zero flash.
                let _ = unsafe { DwmFlush() };
                Ok(())
            }
            GenieHandoffStrategy::PathBRestoreOverlapHold(hold_config) => {
                let mut fsm = HandoffHoldFsm::new(hold_config);
                fsm.begin_hold();
                // The pre-minimize snapshot currently in the sheet becomes the OPAQUE underlay:
                // live WGC frames sampled during the hold are composited over it, so a Win11
                // HostBackdrop / Acrylic window still at `~0.70` alpha never shows bare wallpaper.
                self.begin_live_underlay();
                // Promote strictly to `HWND_TOPMOST` right before `SW_RESTORE` so even an
                // Always-on-Top (`WS_EX_TOPMOST`) target window (e.g., Task Manager or pinned
                // WeChat) cannot flash above our `opacity == 1.0` cover.
                self.ensure_overlay_z_order(0);
                if let Some(cb) = callbacks.on_end_handoff.take() {
                    cb(&self.dev);
                }
                // Re-assert `HWND_TOPMOST` immediately after `SW_RESTORE`/`SetForegroundWindow`
                // in case activation promoted a `WS_EX_TOPMOST` target above the overlay.
                self.ensure_overlay_z_order(0);
                let res = self.run_overlap_hold_and_dissolve(
                    &mut fsm,
                    final_rows,
                    look,
                    origin,
                    callbacks,
                    last_present,
                );
                self.end_live_underlay();
                res
            }
        }
    }

    fn run_overlap_hold_and_dissolve(
        &mut self,
        fsm: &mut HandoffHoldFsm,
        final_rows: &[(f64, f64, f64)],
        look: GenieLook,
        origin: (f64, f64),
        callbacks: &mut GenieAnimationCallbacks<'_>,
        last_present: &mut std::time::Instant,
    ) -> Result<()> {
        let hold_started = std::time::Instant::now();
        while fsm.phase() == HandoffPhase::Holding {
            self.pump_messages();
            self.ensure_overlay_z_order(0);
            // Drain the newest live WGC frame into the sheet FIRST (also feeds the readiness
            // latch), then draw it over the opaque underlay at full opacity.
            self.poll_and_apply_live_frame(callbacks);
            self.draw_hold_frame(final_rows, look, origin, fsm.opacity())?;
            let _ = unsafe { self._dcomp.Commit() };

            // Probe WGC FIRST, then flush: a brand-new frame observed before this `DwmFlush()` is
            // guaranteed to be composited by DWM before the overlay starts dissolving, so the
            // "real window ready" signal is always (fresh frame) + (DWM composition commit).
            let wgc_new_frame = callbacks
                .poll_handoff_ready
                .as_deref_mut()
                .is_some_and(|poll| poll(&self.dev, &self.ctx));
            let dwm_flushed = wait_dwm_flush_or_vblank(last_present);
            let elapsed_ms = hold_started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
            fsm.on_hold_tick(wgc_new_frame, dwm_flushed, elapsed_ms);
        }

        while fsm.phase() == HandoffPhase::Dissolving {
            self.pump_messages();
            self.ensure_overlay_z_order(0);
            self.poll_and_apply_live_frame(callbacks);
            let (alpha, next_phase) = fsm.advance_dissolve_frame();
            self.draw_hold_frame(final_rows, look, origin, alpha)?;
            let _ = unsafe { self._dcomp.Commit() };
            let _ = wait_dwm_flush_or_vblank(last_present);
            if next_phase == HandoffPhase::Complete {
                break;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn play_animation_with_handoff_inner<'a>(
        &mut self,
        initial_bgra: &[u8],
        tex_w: u32,
        tex_h: u32,
        win: GenieRect,
        icon: GenieRect,
        look: GenieLook,
        duration_ms: u32,
        reduce_motion: bool,
        insert_after_hwnd: isize,
        strategy: GenieHandoffStrategy,
        mut callbacks: GenieAnimationCallbacks<'a>,
    ) -> Result<()> {
        let area = win.union(&icon).grow(8.0);
        let ox = area.x.floor() as i32;
        let oy = area.y.floor() as i32;
        let ow = (area.w.ceil().max(0.0) as u32).max(8);
        let oh = (area.h.ceil().max(0.0) as u32).max(8);
        self.set_area(ox, oy, ow, oh, insert_after_hwnd)?;

        if !initial_bgra.is_empty() || tex_w > 0 || tex_h > 0 {
            self.update_texture_bgra(initial_bgra, tex_w, tex_h)?;
        }
        // Pull an already-arrived live WGC texture before Frame 0 when available.
        self.poll_and_apply_live_frame(&mut callbacks);
        if self.active_texture.is_none() {
            return Err(CompositorError::win32(
                "GenieTextureUpload",
                "missing initial BGRA buffer and no active GPU texture",
            ));
        }

        let origin = (f64::from(ox), f64::from(oy));
        let reverse = strategy.is_reverse();

        if reduce_motion {
            let fade_secs = (f64::from(duration_ms.clamp(16, 80))) / 1000.0;
            let static_rows = compute_genie_mesh_rows(win, icon, 0.0);
            let init_alpha = if reverse { 0.0 } else { 1.0 };
            self.draw_active_frame(&static_rows, look, origin, init_alpha)?;
            unsafe {
                let _ = self._dcomp.Commit();
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.pump_messages();
            let mut last_present = std::time::Instant::now();

            if matches!(strategy, GenieHandoffStrategy::PathBMinimizeImmediate) {
                let _ = wait_dwm_flush_or_vblank(&mut last_present);
            }
            if let Some(cb) = callbacks.on_after_frame0.take() {
                cb(&self.dev);
            }

            let started = std::time::Instant::now();
            loop {
                self.pump_messages();
                self.poll_and_apply_live_frame(&mut callbacks);
                let u = compute_genie_wall_progress(started.elapsed().as_secs_f64(), fade_secs);
                let alpha = if reverse { u as f32 } else { (1.0 - u) as f32 };
                self.draw_active_frame(&static_rows, look, origin, alpha)?;
                if u >= 1.0 {
                    self.finish_end_handoff(
                        strategy,
                        &static_rows,
                        look,
                        origin,
                        &mut callbacks,
                        &mut last_present,
                    )?;
                    break;
                }
                pace_genie_frame(&mut last_present);
            }
            return Ok(());
        }

        // Pre-present Frame 0 BEFORE showing the overlay HWND so DWM never flashes an empty surface.
        let p0 = if reverse { 1.0 } else { 0.0 };
        let rows0 = compute_genie_mesh_rows(win, icon, p0);
        let alpha0 = smoothstep((1.0 - p0) / 0.22) as f32;
        self.draw_active_frame(&rows0, look, origin, alpha0)?;
        unsafe {
            let _ = self._dcomp.Commit();
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.pump_messages();
        let mut last_present = std::time::Instant::now();

        // In Path B Minimize, wait 1 DWM composition cycle so the pixel-exact Genie Frame 0 is
        // visible on screen BEFORE minimizing the underlying OS window (zero empty-wallpaper flash).
        if matches!(strategy, GenieHandoffStrategy::PathBMinimizeImmediate) {
            let _ = wait_dwm_flush_or_vblank(&mut last_present);
        }
        if let Some(cb) = callbacks.on_after_frame0.take() {
            cb(&self.dev);
        }

        let total_secs = (f64::from(duration_ms.max(80))) / 1000.0;
        let started_wall = std::time::Instant::now();
        let mut first_frame = true;

        loop {
            self.pump_messages();
            self.poll_and_apply_live_frame(&mut callbacks);
            let u = if first_frame {
                first_frame = false;
                0.0
            } else {
                compute_genie_wall_progress(started_wall.elapsed().as_secs_f64(), total_secs)
            };

            let progress = if reverse { 1.0 - u } else { u };
            let rows = compute_genie_mesh_rows(win, icon, progress);
            let tail_alpha = smoothstep((1.0 - progress) / 0.22) as f32;
            let mut frame_look = look;
            frame_look.radius =
                look.radius + (look.radius.max(12.0) - look.radius) * (progress as f32);
            self.draw_active_frame(&rows, frame_look, origin, tail_alpha)?;

            if u >= 1.0 {
                self.finish_end_handoff(
                    strategy,
                    &rows,
                    look,
                    origin,
                    &mut callbacks,
                    &mut last_present,
                )?;
                break;
            }

            pace_genie_frame(&mut last_present);
        }
        Ok(())
    }
}

impl Drop for GpuGenieOverlay {
    fn drop(&mut self) {
        self.release_buffers();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genie_mesh_rows_endpoints_and_monotonicity_hold() {
        let win = GenieRect {
            x: 120.0,
            y: 80.0,
            w: 1000.0,
            h: 700.0,
        };
        let icon = GenieRect {
            x: 900.0,
            y: 1360.0,
            w: 48.0,
            h: 48.0,
        };

        let at_start = compute_genie_mesh_rows(win, icon, 0.0);
        assert_eq!(at_start.len(), GENIE_MESH_ROWS + 1);
        assert!((at_start[0].0 - win.x).abs() < 1e-6);
        assert!((at_start[0].1 - win.right()).abs() < 1e-6);
        assert!((at_start[0].2 - win.y).abs() < 1e-6);
        assert!((at_start[GENIE_MESH_ROWS].2 - win.bottom()).abs() < 1e-6);

        let at_mid = compute_genie_mesh_rows(win, icon, 0.5);
        for pair in at_mid.windows(2) {
            assert!(pair[0].2 <= pair[1].2 + 1e-9);
            assert!(pair[0].0 < pair[0].1);
        }
        let top_w = at_mid[0].1 - at_mid[0].0;
        let bot_w = at_mid[GENIE_MESH_ROWS].1 - at_mid[GENIE_MESH_ROWS].0;
        assert!(top_w > bot_w, "funnel top must remain wider than pinched throat at p=0.5");

        let at_end = compute_genie_mesh_rows(win, icon, 1.0);
        for &(l, r, y) in &at_end {
            assert!(
                y >= icon.y && y <= icon.bottom(),
                "collapsed tail y={y} must stay inside icon [{}..{}]",
                icon.y,
                icon.bottom()
            );
            assert!(
                l >= icon.x && r <= icon.right() && l < r,
                "collapsed tail [{l}..{r}] must stay strictly inside icon [{}..{}]",
                icon.x,
                icon.right()
            );
        }
    }

    #[test]
    fn genie_rect_union_and_look_flat_work_cleanly() {
        let a = GenieRect {
            x: 100.0,
            y: 200.0,
            w: 400.0,
            h: 300.0,
        };
        let b = GenieRect {
            x: 600.0,
            y: 900.0,
            w: 48.0,
            h: 48.0,
        };
        let u = a.union(&b);
        assert_eq!(u.x, 100.0);
        assert_eq!(u.y, 200.0);
        assert_eq!(u.w, 548.0);
        assert_eq!(u.h, 748.0);

        let flat = GenieLook::flat(800.0, 600.0);
        assert_eq!(flat.radius, 0.0);
        assert_eq!(flat.shadow, 0.0);
        assert_eq!(flat.margin, 0.0);
    }

    #[test]
    fn placeholder_bgra_clamps_dimensions_and_composites_icon() {
        let (zw, zh, zbuf) = synthesize_genie_placeholder_bgra(0, 0, None);
        assert_eq!((zw, zh), (320, 220));
        assert_eq!(zbuf.len(), 320 * 220 * 4);

        let (sw, sh, _) = synthesize_genie_placeholder_bgra(40, 20, None);
        assert_eq!((sw, sh), (128, 96));

        let (lw, lh, plain_buf) = synthesize_genie_placeholder_bgra(1920, 1080, None);
        assert_eq!((lw, lh), (640, 360));
        assert_eq!(plain_buf.len(), 640 * 360 * 4);

        // Straight RGBA bright red icon (16x16) composited over center of the same card.
        let mut icon = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            icon.extend_from_slice(&[240, 32, 48, 255]);
        }
        let (cw, ch, icon_buf) = synthesize_genie_placeholder_bgra(1920, 1080, Some((16, 16, &icon)));
        assert_eq!((cw, ch), (640, 360));
        let center_idx = ((ch as usize / 2) * cw as usize + (cw as usize / 2)) * 4;
        // Red R=240 (offset +2 in BGRA), G=32 (+1), B=48 (+0)
        assert_eq!(icon_buf[center_idx], 48);
        assert_eq!(icon_buf[center_idx + 1], 32);
        assert_eq!(icon_buf[center_idx + 2], 240);
        assert_eq!(icon_buf[center_idx + 3], 255);
        assert_ne!(
            &plain_buf[center_idx..center_idx + 3],
            &icon_buf[center_idx..center_idx + 3]
        );
    }

    fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut c = 0xffff_ffffu32;
            for &b in bytes {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 != 0 {
                        0xedb8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }

        let row_bytes = width as usize * 4;
        let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
        for y in 0..height as usize {
            raw.push(0); // filter = None
            let s = y * row_bytes;
            raw.extend_from_slice(&rgba[s..s + row_bytes]);
        }

        let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 2) * 5 + 6);
        zlib.extend_from_slice(&[0x78, 0x01]);
        let chunks: Vec<&[u8]> = if raw.is_empty() {
            vec![&[]]
        } else {
            raw.chunks(65535).collect()
        };
        for (idx, block) in chunks.iter().enumerate() {
            let last = u8::from(idx + 1 == chunks.len());
            zlib.push(last);
            let len = block.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in &raw {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let adler = (s2 << 16) | s1;
        zlib.extend_from_slice(&adler.to_be_bytes());

        let mut png = Vec::with_capacity(zlib.len() + 64);
        png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&width.to_be_bytes());
        ihdr[4..8].copy_from_slice(&height.to_be_bytes());
        ihdr[8] = 8;
        ihdr[9] = 6; // RGBA
        write_chunk(&mut png, b"IHDR", &ihdr);
        write_chunk(&mut png, b"IDAT", &zlib);
        write_chunk(&mut png, b"IEND", &[]);
        png
    }

    #[test]
    fn render_genie_gpu_contact_sheet_and_verify_invariants() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_USAGE_STAGING,
        };

        let Ok(mut gpu) = GpuGenieOverlay::new() else {
            return;
        };

        let panel_w = 420u32;
        let panel_h = 460u32;
        let win = GenieRect {
            x: 36.0,
            y: 28.0,
            w: 320.0,
            h: 220.0,
        };
        let icon = GenieRect {
            x: 274.0,
            y: 392.0,
            w: 44.0,
            h: 44.0,
        };
        let look = GenieLook {
            w: win.w as f32,
            h: win.h as f32,
            margin: 0.0,
            radius: 10.0,
            sigma: 1.0,
            shadow: 0.0,
            drop_y: 0.0,
        };

        // Build a crisp realistic window BGRA texture (traffic lights + header + sidebar + cards).
        let tw = win.w as u32;
        let th = win.h as u32;
        let mut tex_bgra = vec![0u8; (tw * th * 4) as usize];
        for y in 0..th {
            for x in 0..tw {
                let (mut r, mut g, mut b) = if y < 28 {
                    (46u8, 49u8, 58u8)
                } else if x < 76 {
                    (34u8, 37u8, 46u8)
                } else if (y / 24 + x / 48) % 2 == 0 {
                    (236u8, 240u8, 248u8)
                } else {
                    (214u8, 224u8, 242u8)
                };
                if (x as i32 - 18).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                    (r, g, b) = (255, 95, 87);
                } else if (x as i32 - 34).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                    (r, g, b) = (254, 188, 46);
                } else if (x as i32 - 50).pow(2) + (y as i32 - 14).pow(2) <= 25 {
                    (r, g, b) = (40, 200, 64);
                }
                if x <= 1 || y <= 1 || x + 2 >= tw || y + 2 >= th {
                    (r, g, b) = (92, 146, 255);
                }
                let i = ((y * tw + x) * 4) as usize;
                tex_bgra[i] = b;
                tex_bgra[i + 1] = g;
                tex_bgra[i + 2] = r;
                tex_bgra[i + 3] = 255;
            }
        }

        gpu.set_area(0, 0, panel_w, panel_h, 0)
            .expect("set_area for offscreen Genie test");
        gpu.update_texture_bgra(&tex_bgra, tw, th)
            .expect("update_texture_bgra");

        let mut resolve_opt = None;
        let mut staging_opt = None;
        unsafe {
            gpu.dev
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: panel_w,
                        Height: panel_h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: SWAPCHAIN_FORMAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        ..Default::default()
                    },
                    None,
                    Some(&mut resolve_opt),
                )
                .expect("CreateTexture2D resolve");
            gpu.dev
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: panel_w,
                        Height: panel_h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: SWAPCHAIN_FORMAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut staging_opt),
                )
                .expect("CreateTexture2D staging");
        }
        let resolve_tex = resolve_opt.expect("resolve texture");
        let staging = staging_opt.expect("staging texture");

        let steps = [0.00_f64, 0.22, 0.42, 0.64, 0.82, 0.94];
        let cols = 3u32;
        let rows_grid = 2u32;
        let sheet_w = panel_w * cols;
        let sheet_h = panel_h * rows_grid;
        let mut sheet_rgba = vec![0u8; (sheet_w * sheet_h * 4) as usize];

        for (idx, &p) in steps.iter().enumerate() {
            let mesh_rows = compute_genie_mesh_rows(win, icon, p);
            let tail_alpha = smoothstep((1.0 - p) / 0.22) as f32;
            let mut frame_look = look;
            frame_look.radius =
                look.radius + (look.radius.max(12.0) - look.radius) * (p as f32);
            gpu.draw_active_frame(&mesh_rows, frame_look, (0.0, 0.0), tail_alpha)
                .expect("draw_active_frame");

            let mut panel_bgra = vec![0u8; (panel_w * panel_h * 4) as usize];
            unsafe {
                let msaa_tex = &gpu.msaa.as_ref().expect("msaa target").0;
                gpu.ctx
                    .ResolveSubresource(&resolve_tex, 0, msaa_tex, 0, SWAPCHAIN_FORMAT);
                gpu.ctx.CopyResource(&staging, &resolve_tex);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.ctx
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .expect("Map staging");
                let pitch = mapped.RowPitch as usize;
                let src = std::slice::from_raw_parts(
                    mapped.pData as *const u8,
                    pitch * panel_h as usize,
                );
                for y in 0..panel_h as usize {
                    let s = y * pitch;
                    let d = y * panel_w as usize * 4;
                    panel_bgra[d..d + panel_w as usize * 4]
                        .copy_from_slice(&src[s..s + panel_w as usize * 4]);
                }
                gpu.ctx.Unmap(&staging, 0);
            }

            // Verify pixel-level invariants on the actual GPU output:
            if idx == 0 {
                // Frame p=0.0: mid-height left/right edges must match win.x=36, win.right()=356 within 1px.
                let mid_y = (win.y + win.h * 0.5) as u32;
                let first_x = (0..panel_w)
                    .find(|&x| panel_bgra[((mid_y * panel_w + x) * 4 + 3) as usize] > 128)
                    .expect("rendered window left edge");
                let last_x = (0..panel_w)
                    .rev()
                    .find(|&x| panel_bgra[((mid_y * panel_w + x) * 4 + 3) as usize] > 128)
                    .expect("rendered window right edge");
                assert!(
                    (first_x as i32 - win.x as i32).abs() <= 1,
                    "p=0 left edge drift: got {first_x}, expected {}",
                    win.x
                );
                assert!(
                    (last_x as i32 + 1 - win.right() as i32).abs() <= 1,
                    "p=0 right edge drift: got {}, expected {}",
                    last_x + 1,
                    win.right()
                );
            }
            if (p - 0.64).abs() < 1e-6 {
                // At p=0.64, top of funnel must still be a wide bell (> 2.8x icon width), NOT a thin stick!
                let top_w = mesh_rows[0].1 - mesh_rows[0].0;
                assert!(
                    top_w > icon.w * 2.8,
                    "p=0.64 funnel top collapsed into stick: width={top_w:.1}, icon.w={}",
                    icon.w
                );
            }
            // No rendered pixel may ever protrude below icon.bottom() + 1px in ANY frame!
            let limit_y = (icon.bottom().ceil() as u32 + 1).min(panel_h);
            for y in limit_y..panel_h {
                for x in 0..panel_w {
                    let a = panel_bgra[((y * panel_w + x) * 4 + 3) as usize];
                    assert_eq!(
                        a, 0,
                        "Genie tail leaked below icon.bottom() at step p={p:.2} ({x},{y}) alpha={a}"
                    );
                }
            }

            // Composite onto contact sheet (Genie layer UNDER translucent Dock capsule + icon!).
            let gx = (idx as u32 % cols) * panel_w;
            let gy = (idx as u32 / cols) * panel_h;
            for y in 0..panel_h {
                for x in 0..panel_w {
                    // Wallpaper gradient
                    let wy = y as f32 / panel_h as f32;
                    let mut dr = 20.0 + 18.0 * (1.0 - wy);
                    let mut dg = 26.0 + 24.0 * (1.0 - wy);
                    let mut db = 42.0 + 38.0 * (1.0 - wy);
                    // Panel border
                    if x == 0 || y == 0 || x + 1 == panel_w || y + 1 == panel_h {
                        (dr, dg, db) = (58.0, 66.0, 86.0);
                    }
                    // Premultiplied Genie pixel over wallpaper
                    let si = ((y * panel_w + x) * 4) as usize;
                    let sb = f32::from(panel_bgra[si]);
                    let sg = f32::from(panel_bgra[si + 1]);
                    let sr = f32::from(panel_bgra[si + 2]);
                    let sa = f32::from(panel_bgra[si + 3]) / 255.0;
                    dr = sr + dr * (1.0 - sa);
                    dg = sg + dg * (1.0 - sa);
                    db = sb + db * (1.0 - sa);

                    // Dock glass capsule (above Genie in Z-order!)
                    let dock_l = 84.0_f32;
                    let dock_r = 352.0_f32;
                    let dock_t = 384.0_f32;
                    let dock_b = 444.0_f32;
                    let xf = x as f32;
                    let yf = y as f32;
                    if xf >= dock_l && xf <= dock_r && yf >= dock_t && yf <= dock_b {
                        let rim = xf <= dock_l + 1.0
                            || xf >= dock_r - 1.0
                            || yf <= dock_t + 1.0
                            || yf >= dock_b - 1.0;
                        let (cr, cg, cb, ca) = if rim {
                            (255.0, 255.0, 255.0, 0.22)
                        } else {
                            (18.0, 18.0, 22.0, 0.42)
                        };
                        dr = cr * ca + dr * (1.0 - ca);
                        dg = cg * ca + dg * (1.0 - ca);
                        db = cb * ca + db * (1.0 - ca);
                    }
                    // Target Dock icon rounded square (above Genie!)
                    if xf >= icon.x as f32
                        && xf <= icon.right() as f32
                        && yf >= icon.y as f32
                        && yf <= icon.bottom() as f32
                    {
                        let ca = 0.88_f32;
                        dr = 64.0 * ca + dr * (1.0 - ca);
                        dg = 156.0 * ca + dg * (1.0 - ca);
                        db = 255.0 * ca + db * (1.0 - ca);
                    }

                    let di = (((gy + y) * sheet_w + (gx + x)) * 4) as usize;
                    sheet_rgba[di] = dr.round().clamp(0.0, 255.0) as u8;
                    sheet_rgba[di + 1] = dg.round().clamp(0.0, 255.0) as u8;
                    sheet_rgba[di + 2] = db.round().clamp(0.0, 255.0) as u8;
                    sheet_rgba[di + 3] = 255;
                }
            }
        }

        if let Ok(out_path) = std::env::var("RUNE_GENIE_SNAPSHOT_PATH")
            && !out_path.trim().is_empty()
        {
            let png = encode_rgba_png(sheet_w, sheet_h, &sheet_rgba);
            std::fs::write(&out_path, png).expect("write RUNE_GENIE_SNAPSHOT_PATH");
        }
    }

    #[test]
    fn genie_wall_clock_progress_is_monotonic_and_clamped_against_vrr_jitter() {
        assert_eq!(compute_genie_wall_progress(0.0, 0.495), 0.0);
        assert!((compute_genie_wall_progress(0.2475, 0.495) - 0.5).abs() < 1e-6);
        assert_eq!(compute_genie_wall_progress(1.2, 0.495), 1.0);
        assert_eq!(compute_genie_wall_progress(-0.05, 0.495), 0.0);
        assert_eq!(compute_genie_wall_progress(0.1, 0.0), 1.0);
        assert_eq!(compute_genie_wall_progress(f64::NAN, 0.495), 1.0);
    }

    #[test]
    fn handoff_hold_fsm_default_config_and_begin_hold_invariants() {
        let cfg = HandoffHoldConfig::default();
        // Mandatory Win11 DWM HostBackdrop / Acrylic re-attach cover (~267 ms) with margin.
        assert_eq!(cfg.min_cover_ms, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS);
        assert_eq!(cfg.min_cover_ms, 300);
        // Fallback residence (no fresh frame ever) must be >= the acrylic cover.
        assert!(cfg.max_hold_ms >= cfg.min_cover_ms);
        assert_eq!(cfg.max_hold_ms, 450);
        assert_eq!(cfg.effective_max_hold_ms(), 450);
        assert_eq!(cfg.dissolve_frames, 2);

        let mut fsm = HandoffHoldFsm::new(cfg);
        assert_eq!(fsm.phase(), HandoffPhase::Animating);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.config(), cfg);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);
        assert!(!fsm.fresh_frame_latched());
        assert!(!fsm.min_cover_elapsed());

        // At t = 1.0 when SC_RESTORE fires, begin_hold MUST enter Holding with opacity == 1.0
        // (never dropping to 0.0 or hiding prematurely).
        fsm.begin_hold();
        assert_eq!(fsm.phase(), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.flush_count(), 0);
        assert_eq!(fsm.elapsed_ms(), 0);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

        // Premature advance_dissolve_frame during Holding must preserve Holding + opacity 1.0.
        assert_eq!(fsm.advance_dissolve_frame(), (1.0, HandoffPhase::Holding));
        assert_eq!(fsm.opacity(), 1.0);

        // A mis-ordered custom config (max < min) can never cut the acrylic cover short.
        let odd = HandoffHoldConfig {
            min_cover_ms: 300,
            max_hold_ms: 110,
            dissolve_frames: 2,
        };
        assert_eq!(odd.effective_max_hold_ms(), 300);
    }

    #[test]
    fn handoff_hold_fsm_never_releases_on_flush_count_alone_only_at_max_hold() {
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
        fsm.begin_hold();

        // VBlank ticks WITHOUT any brand-new WGC frame (silent GDI window): the old 2-flush
        // early release (~33-66ms) that exposed half-transparent GPU windows MUST never fire,
        // and neither may the bare flush count end the acrylic cover early.
        for (i, elapsed) in [16u32, 33, 66, 99, 150, 266, 299, 350, 449].into_iter().enumerate() {
            let flushes = i as u32 + 1;
            assert_eq!(
                fsm.on_hold_tick(false, true, elapsed),
                HandoffPhase::Holding,
                "flush #{flushes} at {elapsed}ms must not release the hold without a fresh frame"
            );
            assert_eq!(fsm.phase(), HandoffPhase::Holding);
            assert_eq!(fsm.opacity(), 1.0);
            assert_eq!(fsm.flush_count(), flushes);
            assert!(!fsm.fresh_frame_latched());
            assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);
        }

        // At elapsed_ms >= effective_max_hold_ms (450): MUST transition to Dissolving so the
        // overlay never hangs on a window that never paints.
        assert_eq!(fsm.on_hold_tick(false, true, 450), HandoffPhase::Dissolving);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.elapsed_ms(), 450);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::MaxHoldElapsed);
        assert!(!fsm.fresh_frame_latched());

        // Linear 2-frame dissolve: 0.5 -> 0.0 -> Complete.
        assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
        assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
        assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
    }

    #[test]
    fn handoff_hold_fsm_releases_only_when_fresh_frame_is_followed_by_dwm_flush() {
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
        fsm.begin_hold();

        // Fresh frame observed on a tick whose DwmFlush failed (headless / RDP): latch it but keep
        // holding at opacity == 1.0 until DWM actually composes it.
        assert_eq!(fsm.on_hold_tick(true, false, 8), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);
        assert!(fsm.fresh_frame_latched());
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

        // A later successful DwmFlush composes the frame, but the 300 ms acrylic cover still
        // wins: nothing releases before the cover has fully elapsed.
        assert_eq!(fsm.on_hold_tick(false, true, 24), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

        // First tick at / after 300 ms with (latched fresh frame + flush) releases.
        assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);

        let (a1, p1) = fsm.advance_dissolve_frame();
        assert!((a1 - 0.5).abs() < 1e-6);
        assert_eq!(p1, HandoffPhase::Dissolving);
        let (a2, p2) = fsm.advance_dissolve_frame();
        assert_eq!(a2, 0.0);
        assert_eq!(p2, HandoffPhase::Complete);
    }

    /// Argus-admin regression: `SC_RESTORE` at `t = 0`, the first brand-new WGC frame is
    /// composed at `t = 30 ms` (crisp text, window alpha still `~0.70`), yet the Win11 DWM
    /// `HostBackdrop` acrylic brush only re-attaches at `~267 ms`. The cover MUST stay at
    /// `opacity == 1.0` for the full `300 ms` and only then dissolve over exactly 2 frames.
    #[test]
    fn handoff_hold_fsm_holds_full_opacity_300ms_acrylic_cover_despite_early_fresh_frame() {
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
        fsm.begin_hold();
        assert_eq!(fsm.phase(), HandoffPhase::Holding);

        // t = 16 ms: a DwmFlush without any frame never releases.
        assert_eq!(fsm.on_hold_tick(false, true, 16), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);

        // t = 30 ms: first brand-new WGC frame + DwmFlush. Latched, but NOT released.
        assert_eq!(fsm.on_hold_tick(true, true, 30), HandoffPhase::Holding, "fresh frame at 30 ms must not end the cover (DWM acrylic gap ~267 ms)");
        assert!(fsm.fresh_frame_latched());
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

        // Every VBlank through 299 ms keeps full opacity.
        for elapsed in [46u32, 63, 80, 100, 133, 166, 200, 233, 266, 283, 299] {
            assert_eq!(
                fsm.on_hold_tick(false, true, elapsed),
                HandoffPhase::Holding,
                "cover must hold at {elapsed} ms"
            );
            assert_eq!(fsm.opacity(), 1.0, "opacity must stay 1.0 at {elapsed} ms");
            assert!(!fsm.min_cover_elapsed() || elapsed >= 300);
        }

        // t = 300 ms: the cover has elapsed AND the fresh frame is composed -> dissolve starts.
        assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);
        assert_eq!(fsm.opacity(), 1.0, "the tick that starts the dissolve is still fully opaque");

        // Exactly 2 frames (~32 ms) of linear fade, then Complete.
        assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
        assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
        assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));

        // Mirror the exact tick schedule above through the pure release predicate as well.
        let probe = HandoffHoldFsm::new(HandoffHoldConfig::default());
        assert_eq!(probe.release_reason_for(true, true, 30), HandoffReleaseReason::None);
        assert_eq!(probe.release_reason_for(true, true, 299), HandoffReleaseReason::None);
        assert_eq!(probe.release_reason_for(true, true, 300), HandoffReleaseReason::FreshFrameComposed);
        assert_eq!(probe.release_reason_for(false, true, 300), HandoffReleaseReason::None);
        assert_eq!(probe.release_reason_for(false, true, 450), HandoffReleaseReason::MaxHoldElapsed);
    }

    #[test]
    fn handoff_hold_fsm_custom_dissolve_steps_and_reentry() {
        let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig {
            min_cover_ms: 0,
            max_hold_ms: 60,
            dissolve_frames: 4,
        });
        fsm.begin_hold();
        assert_eq!(fsm.on_hold_tick(true, true, 16), HandoffPhase::Dissolving);
        let (a1, p1) = fsm.advance_dissolve_frame();
        let (a2, p2) = fsm.advance_dissolve_frame();
        let (a3, p3) = fsm.advance_dissolve_frame();
        let (a4, p4) = fsm.advance_dissolve_frame();
        assert!((a1 - 0.75).abs() < 1e-6 && p1 == HandoffPhase::Dissolving);
        assert!((a2 - 0.50).abs() < 1e-6 && p2 == HandoffPhase::Dissolving);
        assert!((a3 - 0.25).abs() < 1e-6 && p3 == HandoffPhase::Dissolving);
        assert_eq!((a4, p4), (0.0, HandoffPhase::Complete));

        // Re-entering begin_hold cleanly resets all counters and opacity to 1.0.
        fsm.begin_hold();
        assert_eq!(fsm.phase(), HandoffPhase::Holding);
        assert_eq!(fsm.opacity(), 1.0);
        assert_eq!(fsm.flush_count(), 0);
        assert_eq!(fsm.elapsed_ms(), 0);
        assert!(!fsm.fresh_frame_latched());
        assert_eq!(fsm.release_reason(), HandoffReleaseReason::None);

        // Zero dissolve frames completes immediately on first dissolve step.
        let mut zero_dissolve = HandoffHoldFsm::new(HandoffHoldConfig {
            min_cover_ms: 0,
            max_hold_ms: 16,
            dissolve_frames: 0,
        });
        zero_dissolve.begin_hold();
        assert_eq!(
            zero_dissolve.on_hold_tick(true, true, 1),
            HandoffPhase::Dissolving
        );
        assert_eq!(
            zero_dissolve.advance_dissolve_frame(),
            (0.0, HandoffPhase::Complete)
        );
    }

    /// The Genie cover HWND must be click-through + never-activating + layered so the user can
    /// operate the real window the instant the Genie reaches `t = 1.0`, even while the opaque
    /// acrylic cover is still held for `300 ms`.
    #[test]
    fn genie_overlay_ex_style_is_click_through_noactivate_and_layered() {
        let bits = GENIE_OVERLAY_EX_STYLE_BITS;
        assert_eq!(bits & WS_EX_TRANSPARENT.0, WS_EX_TRANSPARENT.0, "mouse / wheel must pass through");
        assert_eq!(bits & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0, "cover must never take foreground");
        assert_eq!(bits & WS_EX_LAYERED.0, WS_EX_LAYERED.0, "layered + DComp alpha composition");
        assert_eq!(bits & WS_EX_TOPMOST.0, WS_EX_TOPMOST.0);
        assert_eq!(bits & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0, "no taskbar button");
        assert_eq!(bits & WS_EX_NOREDIRECTIONBITMAP.0, WS_EX_NOREDIRECTIONBITMAP.0);
        // `WS_EX_APPWINDOW` (0x00040000): never a taskbar-eligible app window.
        assert_eq!(bits & 0x0004_0000, 0, "never a taskbar-eligible app window");
        assert_eq!(genie_overlay_ex_style().0, bits);
    }

    #[test]
    fn resolve_texture_crop_handles_none_clamping_and_invalid_rects() {
        assert_eq!(resolve_texture_crop(1920, 1080, None), Some((0, 0, 1920, 1080)));
        assert_eq!(resolve_texture_crop(0, 1080, None), None);
        assert_eq!(resolve_texture_crop(1920, 0, None), None);
        assert_eq!(
            resolve_texture_crop(128, 96, Some((8, 4, 112, 88))),
            Some((8, 4, 112, 88))
        );
        // Oversized width/height clamped cleanly to texture bounds.
        assert_eq!(
            resolve_texture_crop(128, 96, Some((100, 80, 64, 64))),
            Some((100, 80, 28, 16))
        );
        // Out-of-bounds origin or zero extent rejected.
        assert_eq!(resolve_texture_crop(128, 96, Some((128, 0, 10, 10))), None);
        assert_eq!(resolve_texture_crop(128, 96, Some((0, 96, 10, 10))), None);
        assert_eq!(resolve_texture_crop(128, 96, Some((10, 10, 0, 10))), None);
        assert_eq!(resolve_texture_crop(128, 96, Some((10, 10, 10, 0))), None);
    }

    /// Only the two restore strategies expand from the Dock icon out to the window.
    #[test]
    fn genie_handoff_strategy_direction_flags() {
        assert!(!GenieHandoffStrategy::PathAMinimizeAtEnd.is_reverse());
        assert!(!GenieHandoffStrategy::PathBMinimizeImmediate.is_reverse());
        assert!(GenieHandoffStrategy::PathARestoreCloaked.is_reverse());
        assert!(
            GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default()).is_reverse()
        );
    }

    /// GPU coverage for the live WGC hot-swap path: `ID3D10Multithread` protection is enabled
    /// on the immediate context, a CPU BGRA snapshot seeds the sheet, a same-dimension D3D11
    /// source texture hot-swaps it WITHOUT reallocating (same `ID3D11Texture2D`), a cropped
    /// source is copied sub-rect into a right-sized sheet whose pixels read back exactly, and
    /// the Path B opaque underlay takes over the live slot until the first live frame arrives.
    #[test]
    fn gpu_d3d11_multithread_and_live_texture_hotswap_reuse_and_crop() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD,
            D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING,
        };
        let Ok(mut gpu) = GpuGenieOverlay::new() else {
            return;
        };

        // 1. Immediate-context multithread protection (WGC frames arrive from a worker thread).
        let mt: ID3D10Multithread = gpu
            .ctx
            .cast()
            .expect("ID3D11DeviceContext -> ID3D10Multithread");
        unsafe {
            assert!(mt.SetMultithreadProtected(true).as_bool());
            assert!(mt.GetMultithreadProtected().as_bool());
        }

        let panel_w = 240u32;
        let panel_h = 160u32;
        gpu.set_area(0, 0, panel_w, panel_h, 0)
            .expect("set_area for offscreen Genie test");
        let win = GenieRect {
            x: 0.0,
            y: 0.0,
            w: panel_w as f64,
            h: panel_h as f64,
        };
        let icon = GenieRect {
            x: 98.0,
            y: 58.0,
            w: 44.0,
            h: 44.0,
        };
        let look = GenieLook::flat(win.w, win.h);
        let rows = compute_genie_mesh_rows(win, icon, 0.0);

        // 2. Seed with an opaque CPU snapshot.
        let mut seed = vec![0u8; (panel_w * panel_h * 4) as usize];
        for i in (0..seed.len()).step_by(4) {
            seed[i..i + 4].copy_from_slice(&[0x20, 0x40, 0xE0, 255]);
        }
        gpu.update_texture_bgra(&seed, panel_w, panel_h)
            .expect("update_texture_bgra");
        let seed_tex = gpu
            .active_texture
            .as_ref()
            .expect("seed texture")
            .tex
            .clone();

        // 3. Same-dimension GPU source: hot-swap MUST reuse the sheet texture object.
        let dev = gpu.dev.clone();
        let ctx = gpu.ctx.clone();
        let make_src = |w: u32, h: u32, fill: [u8; 4]| -> ID3D11Texture2D {
            let mut opt = None;
            unsafe {
                dev.CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: w,
                            Height: h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: SWAPCHAIN_FORMAT,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_DYNAMIC,
                            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                            ..Default::default()
                        },
                        None,
                        Some(&mut opt),
                    )
                    .expect("CreateTexture2D(src)");
            }
            let tex = opt.expect("src texture");
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                ctx.Map(&tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                    .expect("Map(src)");
                let pitch = mapped.RowPitch as usize;
                let dst = std::slice::from_raw_parts_mut(
                    mapped.pData as *mut u8,
                    pitch * h as usize,
                );
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        dst[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&fill);
                    }
                }
                ctx.Unmap(&tex, 0);
            }
            tex
        };
        let live_full = make_src(panel_w, panel_h, [0x10, 0x90, 0x30, 255]);
        gpu.update_texture_from_d3d11(&live_full, None)
            .expect("hot-swap full frame");
        assert!(
            gpu.active_texture
                .as_ref()
                .is_some_and(|t| t.tex == seed_tex && t.width == panel_w && t.height == panel_h),
            "same-dimension live frame MUST reuse the existing sheet texture"
        );

        // 4. Cropped source (Win11 invisible resize borders stripped): new sized sheet.
        let crop = (16u32, 8u32, 128u32, 96u32);
        let live_big = make_src(200, 140, [0xF0, 0x60, 0x20, 255]);
        gpu.update_texture_from_d3d11(&live_big, Some(crop))
            .expect("hot-swap cropped frame");
        let active = gpu
            .active_texture
            .as_ref()
            .expect("cropped sheet texture");
        assert_eq!((active.width, active.height), (128, 96));
        assert_ne!(active.tex, seed_tex, "dimension change MUST reallocate the sheet");

        // 5. Read the sheet back: sampled pixels must be the cropped source fill.
        let mut staging_opt = None;
        unsafe {
            gpu.dev
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 128,
                        Height: 96,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: SWAPCHAIN_FORMAT,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut staging_opt),
                )
                .expect("CreateTexture2D(staging)");
        }
        let staging = staging_opt.expect("staging texture");
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            // The sheet carries a full mip chain (`MipLevels = 0` + `GENERATE_MIPS`), so copy
            // mip level 0 explicitly (CopyResource would demand identical descriptions).
            gpu.ctx
                .CopySubresourceRegion(&staging, 0, 0, 0, 0, &active.tex, 0, None);
            gpu.ctx
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("Map(staging)");
        }
        let pitch = mapped.RowPitch as usize;
        let readback = unsafe { std::slice::from_raw_parts(mapped.pData as *const u8, pitch * 96) };
        for y in [0usize, 48, 95] {
            for x in [0usize, 64, 127] {
                let i = y * pitch + x * 4;
                assert_eq!(
                    &readback[i..i + 4],
                    &[0xF0, 0x60, 0x20, 255],
                    "hot-swapped pixel ({x},{y}) must match the cropped live source"
                );
            }
        }
        unsafe { gpu.ctx.Unmap(&staging, 0) };

        // 6. Path B opaque underlay: the snapshot takes over the underlay slot, the live slot is
        //    vacated until the first live frame, and release_buffers drops everything again.
        gpu.update_texture_bgra(&seed, panel_w, panel_h)
            .expect("re-seed snapshot");
        assert!(gpu.begin_live_underlay(), "snapshot must become the underlay");
        assert!(gpu.live_underlay_active());
        assert!(
            !gpu.has_live_texture(),
            "live slot is vacated until the first live frame"
        );
        let translucent = make_src(panel_w, panel_h, [0x16, 0x2C, 0x9C, 178]);
        gpu.update_texture_from_d3d11(&translucent, None)
            .expect("translucent live frame");
        assert!(gpu.has_live_texture());
        gpu.draw_active_frame(&rows, look, (0.0, 0.0), 1.0)
            .expect("draw_active_frame over underlay");
        assert!(gpu.underlay_texture.is_some());
        gpu.end_live_underlay();
        assert!(!gpu.live_underlay_active());
        gpu.release_buffers();
        assert!(
            gpu.underlay_texture.is_none(),
            "release_buffers drops the underlay"
        );
    }
}
