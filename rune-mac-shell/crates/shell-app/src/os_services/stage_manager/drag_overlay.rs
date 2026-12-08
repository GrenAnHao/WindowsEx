//! Drag intent lock (`TitlebarMove` vs `BorderResize`), borderless sidebar drag session state,
//! detached 3D floating card preview (zero blue boxes), and neutral frosted `+N` overflow badge SRVs.

use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::slice;

use shell_ui::{GroupPose3D, StageId};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    ID3D11Device, ID3D11ShaderResourceView,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FW_SEMIBOLD, HBITMAP,
    HDC, HFONT, HGDIOBJ, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::w;

use super::drag_freeze::DragFreezeSession;
use super::overlay_scene::StageCardDrawCmd;

/// Drag intent locked ONCE on `EVENT_SYSTEM_MOVESIZESTART` from pointer position vs window borders
/// so mid-drag Aero Snap geometry previews NEVER flip a titlebar move into `BorderResize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragIntent {
    TitlebarMove,
    BorderResize,
}

/// Evaluates drag intent once at `MOVESIZESTART` using cursor `pt_start_px` and `orig_rect_px`:
/// outside the `10 px` outer border resize grab ring -> permanently locked to `TitlebarMove`.
pub fn classify_drag_intent_at_start(
    pt_start_px: (i32, i32),
    orig_rect_px: (i32, i32, i32, i32),
    dpi_scale: f32,
) -> DragIntent {
    let ring = (10.0 * dpi_scale.max(1.0)).round() as i32;
    let (l, t, r, b) = orig_rect_px;
    let (px, py) = pt_start_px;
    if r <= l + ring * 2 || b <= t + ring * 2 {
        return DragIntent::TitlebarMove;
    }
    let in_border_ring =
        px < l + ring || px > r - ring || py < t + ring || py > b - ring;
    if in_border_ring {
        DragIntent::BorderResize
    } else {
        DragIntent::TitlebarMove
    }
}

/// Active sidebar card or group drag session matching `macos_3d_1.html` relative-anchor grab math.
#[derive(Clone, Debug)]
pub(super) struct SidebarDragSession {
    pub(super) monitor: String,
    pub(super) src_slot: usize,
    pub(super) src_sid: StageId,
    pub(super) single_hwnd: Option<isize>,
    pub(super) win_ids: Vec<isize>,
    pub(super) cur_phys: (i32, i32),
    pub(super) init_w_dip: f32,
    pub(super) init_h_dip: f32,
    pub(super) init_rot_rad: f32,
    pub(super) rel_grab_x: f32,
    pub(super) rel_grab_y: f32,
    pub(super) start_dist_from_edge_dip: f32,
    pub(super) detached: bool,
    pub(super) over_desktop: bool,
    pub(super) target_sidebar_slot: Option<usize>,
    pub(super) gap_insert_index: Option<usize>,
}

#[derive(Default)]
pub(super) struct StageDragVisualState {
    pub(super) external: Option<DragFreezeSession>,
    pub(super) sidebar: Option<SidebarDragSession>,
    overflow_badges: HashMap<usize, (ID3D11ShaderResourceView, f32, f32)>,
}

struct OwnedDc(HDC);
impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedGdiObj(HGDIOBJ);
impl Drop for OwnedGdiObj {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

impl StageDragVisualState {
    pub(super) fn pill_overflow_badge(
        &mut self,
        device: &ID3D11Device,
        extra: usize,
    ) -> Option<(ID3D11ShaderResourceView, f32, f32)> {
        if extra == 0 {
            return None;
        }
        if let Some(hit) = self.overflow_badges.get(&extra) {
            return Some(hit.clone());
        }
        let label = format!("+{extra}");
        let built = build_glass_count_badge_srv(device, &label)?;
        self.overflow_badges.insert(extra, built.clone());
        Some(built)
    }
}

pub(super) fn push_pill_draw_cmd(
    srv: ID3D11ShaderResourceView,
    w_dip: f32,
    h_dip: f32,
    center_mon_dip: (f32, f32),
    out_cards: &mut Vec<StageCardDrawCmd>,
) {
    let cx = center_mon_dip.0;
    let cy = center_mon_dip.1;
    out_cards.push(StageCardDrawCmd {
        pose: GroupPose3D {
            pivot: [cx, cy, 0.0],
            theta_y_rad: 0.0,
            group_scale: 1.0,
            group_tx: 0.0,
        },
        center_rel_pivot: [0.0, 0.0, 0.0],
        width_dip: w_dip,
        height_dip: h_dip,
        corner_radius_dip: h_dip * 0.5,
        edge_sign: 1.0,
        dim_alpha: 0.0,
        border_alpha: 0.0,
        shadow_alpha: 0.0,
        opacity: 1.0,
        has_thumbnail: true,
        direct_quad: true,
        dark_mode: true,
        reduce_transparency: false,
        srv,
        use_linear_lod0: false,
        perspective_d_override: None,
        shadow_margin_override: None,
    });
}

fn build_glass_count_badge_srv(
    device: &ID3D11Device,
    label: &str,
) -> Option<(ID3D11ShaderResourceView, f32, f32)> {
    let w_dip = if label.len() <= 2 { 30.0_f32 } else { 36.0_f32 };
    let h_dip = 22.0_f32;
    let pw = (w_dip * 2.0) as i32;
    let ph = (h_dip * 2.0) as i32;
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: pw,
            biHeight: -ph,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..zeroed_header()
        },
        bmiColors: [Default::default()],
    };
    let dc = OwnedDc(unsafe { CreateCompatibleDC(None) });
    if dc.0.0.is_null() {
        return None;
    }
    let dib_raw: HBITMAP =
        unsafe { CreateDIBSection(Some(dc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }.ok()?;
    let _dib_guard = OwnedGdiObj(HGDIOBJ(dib_raw.0));
    if bits_ptr.is_null() {
        return None;
    }
    let prev_bmp = unsafe { SelectObject(dc.0, HGDIOBJ(dib_raw.0)) };
    let font_raw: HFONT = unsafe {
        CreateFontW(
            22,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    let _font_guard = OwnedGdiObj(HGDIOBJ(font_raw.0));
    let prev_font = unsafe { SelectObject(dc.0, HGDIOBJ(font_raw.0)) };
    let byte_len = (pw as usize) * (ph as usize) * 4;
    let px = unsafe { slice::from_raw_parts_mut(bits_ptr.cast::<u8>(), byte_len) };
    px.fill(0);
    let mut rc = windows::Win32::Foundation::RECT {
        left: 0,
        top: 0,
        right: pw,
        bottom: ph,
    };
    let mut wide: Vec<u16> = label.encode_utf16().collect();
    unsafe {
        let _ = SetBkMode(dc.0, TRANSPARENT);
        let _ = SetTextColor(dc.0, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let _ = DrawTextW(
            dc.0,
            &mut wide,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        let _ = SelectObject(dc.0, prev_font);
        let _ = SelectObject(dc.0, prev_bmp);
    }
    let half_w = pw as f32 * 0.5;
    let half_h = ph as f32 * 0.5;
    let rad = half_h - 1.5;
    for y in 0..ph {
        for x in 0..pw {
            let idx = ((y * pw + x) * 4) as usize;
            let txt_cov = (px[idx].max(px[idx + 1]).max(px[idx + 2]) as f32 / 255.0).clamp(0.0, 1.0);
            let fx = (x as f32 + 0.5 - half_w).abs();
            let fy = (y as f32 + 0.5 - half_h).abs();
            let dx = (fx - (half_w - half_h)).max(0.0);
            let d = dx.hypot(fy) - rad;
            let body_cov = (0.75 - d).clamp(0.0, 1.0);
            if body_cov <= 0.001 {
                px[idx..idx + 4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let rim = if d >= -2.2 { 1.0 } else { 0.0 };
            let bg_a = 0.84 * body_cov;
            let (bg_r, bg_g, bg_b) = (32.0 + 170.0 * rim, 38.0 + 175.0 * rim, 52.0 + 185.0 * rim);
            let out_r = txt_cov * 255.0 + (1.0 - txt_cov) * bg_r * bg_a;
            let out_g = txt_cov * 255.0 + (1.0 - txt_cov) * bg_g * bg_a;
            let out_b = txt_cov * 255.0 + (1.0 - txt_cov) * bg_b * bg_a;
            let out_a = (txt_cov + bg_a * (1.0 - txt_cov)).clamp(0.0, 1.0);
            px[idx] = out_b.round().clamp(0.0, 255.0) as u8;
            px[idx + 1] = out_g.round().clamp(0.0, 255.0) as u8;
            px[idx + 2] = out_r.round().clamp(0.0, 255.0) as u8;
            px[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: pw as u32,
        Height: ph as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: px.as_ptr().cast(),
        SysMemPitch: (pw as u32) * 4,
        SysMemSlicePitch: byte_len as u32,
    };
    let mut tex_opt = None;
    unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex_opt)) }.ok()?;
    let tex = tex_opt?;
    let mut srv_opt = None;
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv_opt)) }.ok()?;
    Some((srv_opt?, w_dip, h_dip))
}

fn zeroed_header() -> BITMAPINFOHEADER {
    unsafe { zeroed() }
}
