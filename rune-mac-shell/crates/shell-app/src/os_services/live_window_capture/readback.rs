//! BGRA visibility probing and tight GPU-to-CPU staging readback helpers.

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::d3d11::create_staging_texture;

const PROBE_TILE_SIZE: u32 = 16;
const PROBE_TILE_COUNT: u32 = 5;

/// Pure helper inspecting a mapped BGRA8 buffer (respecting `row_pitch`) for non-transparent,
/// non-zero visible RGB content (`a > 0 && (b | g | r) > 0`).
pub(crate) fn bgra_buffer_has_visible_content(
    bgra: &[u8],
    width: u32,
    height: u32,
    row_pitch: u32,
) -> bool {
    let Some(row_bytes) = (width as usize).checked_mul(4) else {
        return false;
    };
    let pitch = row_pitch as usize;
    if width == 0 || height == 0 || pitch < row_bytes {
        return false;
    }
    let Some(min_len) = (height as usize)
        .checked_sub(1)
        .and_then(|r| r.checked_mul(pitch))
        .and_then(|off| off.checked_add(row_bytes))
    else {
        return false;
    };
    if bgra.len() < min_len {
        return false;
    }

    for y in 0..(height as usize) {
        let row = &bgra[y * pitch..y * pitch + row_bytes];
        for px in row.as_chunks::<4>().0 {
            if px[3] > 0 && (px[0] > 0 || px[1] > 0 || px[2] > 0) {
                return true;
            }
        }
    }
    false
}

/// Pure helper returning `true` if any pixel in a tight BGRA8 buffer has non-zero alpha (`a > 0`).
pub(super) fn bgra_buffer_has_any_alpha(bgra: &[u8]) -> bool {
    bgra.as_chunks::<4>().0.iter().any(|px| px[3] > 0)
}

/// Fast GPU-to-staging probe verifying whether `tex` contains visible non-transparent RGB pixels.
///
/// For windows larger than `128x128`, samples 5 interior `16x16` tiles (top-center titlebar,
/// center, upper-left, upper-right, lower-center) into a single `80x16` (`5 KB`) staging texture
/// so Path B `HandoffHold` can verify a non-empty WGC frame in sub-millisecond time even at 4K.
pub fn check_frame_has_visible_content(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
    width: u32,
    height: u32,
) -> bool {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        tex.GetDesc(&mut desc);
    }
    let eff_w = width.min(desc.Width);
    let eff_h = height.min(desc.Height);
    if eff_w == 0 || eff_h == 0 {
        return false;
    }

    let format = if desc.Format.0 == 0 {
        DXGI_FORMAT_B8G8R8A8_UNORM
    } else {
        desc.Format
    };

    let (stage_w, stage_h, staging) = if eff_w <= 128 && eff_h <= 128 {
        let Some(st) = create_staging_texture(device, eff_w, eff_h, format) else {
            return false;
        };
        let src_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: eff_w,
            bottom: eff_h,
            back: 1,
        };
        unsafe {
            context.CopySubresourceRegion(&st, 0, 0, 0, 0, tex, 0, Some(&src_box));
        }
        (eff_w, eff_h, st)
    } else {
        let tile = PROBE_TILE_SIZE.min(eff_w).min(eff_h);
        let sw = tile * PROBE_TILE_COUNT;
        let sh = tile;
        let Some(st) = create_staging_texture(device, sw, sh, format) else {
            return false;
        };
        let max_x = eff_w - tile;
        let max_y = eff_h - tile;
        let origins = [
            // 1. Top-center titlebar / chrome strip (avoids 8px border)
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), (eff_h / 12).clamp(8, 24).min(max_y)),
            // 2. Center of window
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), (eff_h / 2).saturating_sub(tile / 2).min(max_y)),
            // 3. Upper-left quadrant
            ((eff_w / 4).min(max_x), (eff_h / 4).min(max_y)),
            // 4. Upper-right quadrant
            (((eff_w * 3) / 4).saturating_sub(tile).min(max_x), (eff_h / 4).min(max_y)),
            // 5. Lower-center quadrant
            ((eff_w / 2).saturating_sub(tile / 2).min(max_x), ((eff_h * 3) / 4).saturating_sub(tile).min(max_y)),
        ];
        for (idx, (ox, oy)) in origins.into_iter().enumerate() {
            let src_box = D3D11_BOX {
                left: ox,
                top: oy,
                front: 0,
                right: ox + tile,
                bottom: oy + tile,
                back: 1,
            };
            unsafe {
                context.CopySubresourceRegion(
                    &st,
                    0,
                    (idx as u32) * tile,
                    0,
                    0,
                    tex,
                    0,
                    Some(&src_box),
                );
            }
        }
        (sw, sh, st)
    };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.is_err() {
        return false;
    }

    let visible = if mapped.pData.is_null() {
        false
    } else {
        let pitch = mapped.RowPitch as usize;
        let total = (stage_h as usize).checked_mul(pitch);
        match total {
            Some(byte_len) if byte_len > 0 => {
                let slice =
                    unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), byte_len) };
                bgra_buffer_has_visible_content(slice, stage_w, stage_h, mapped.RowPitch)
            }
            _ => false,
        }
    };

    unsafe {
        context.Unmap(&staging, 0);
    }
    visible
}

pub(super) fn readback_cropped_bgra(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
) -> Option<Vec<u8>> {
    if crop_w == 0 || crop_h == 0 {
        return None;
    }
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        tex.GetDesc(&mut desc);
    }
    if crop_x.checked_add(crop_w)? > desc.Width || crop_y.checked_add(crop_h)? > desc.Height {
        return None;
    }

    let format = if desc.Format.0 == 0 {
        DXGI_FORMAT_B8G8R8A8_UNORM
    } else {
        desc.Format
    };
    let staging = create_staging_texture(device, crop_w, crop_h, format)?;
    let src_box = D3D11_BOX {
        left: crop_x,
        top: crop_y,
        front: 0,
        right: crop_x + crop_w,
        bottom: crop_y + crop_h,
        back: 1,
    };
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, 0, Some(&src_box));
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.ok()?;

    let row_bytes = (crop_w as usize).checked_mul(4);
    let out_len = row_bytes.and_then(|rb| rb.checked_mul(crop_h as usize));
    let pitch = mapped.RowPitch as usize;

    let result = match (row_bytes, out_len) {
        (Some(rb), Some(total)) if !mapped.pData.is_null() && pitch >= rb => {
            let mut out = vec![0u8; total];
            let src_base = mapped.pData.cast::<u8>();
            for y in 0..(crop_h as usize) {
                let src_row = unsafe { std::slice::from_raw_parts(src_base.add(y * pitch), rb) };
                out[y * rb..(y + 1) * rb].copy_from_slice(src_row);
            }
            Some(out)
        }
        _ => None,
    };

    unsafe {
        context.Unmap(&staging, 0);
    }
    result
}
