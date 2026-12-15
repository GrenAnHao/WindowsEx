use std::sync::Arc;

use macos_optical::{MipmapIconHandle, MipmapIconPayload};
use rune::Pixels;

use crate::dock::{DOCK_DOT_LIGHT_LUMA_HIGH, DOCK_DOT_LIGHT_LUMA_LOW};

/// Evaluates wallpaper luminance hysteresis (`> 0.53` -> dark running dots, `<= 0.45` -> light
/// running dots) to prevent flicker near the brightness boundary.
#[inline]
pub fn next_dark_running_dots_for_luma(current_dark_dots: bool, mean_luma: f32) -> bool {
    if !mean_luma.is_finite() {
        return current_dark_dots;
    }
    if current_dark_dots {
        mean_luma > DOCK_DOT_LIGHT_LUMA_LOW
    } else {
        mean_luma > DOCK_DOT_LIGHT_LUMA_HIGH
    }
}

/// Upper luminance threshold (`> 0.56`) switching `TahoeTransparent` MenuBar text & glyphs to
/// dark ink over bright desktop wallpapers.
pub const MENUBAR_LIGHT_LUMA_HIGH: f32 = 0.56;
/// Lower luminance threshold (`<= 0.48`) switching `TahoeTransparent` MenuBar text & glyphs back
/// to white ink over dark desktop wallpapers.
pub const MENUBAR_LIGHT_LUMA_LOW: f32 = 0.48;

/// Evaluates wallpaper top-strip luminance hysteresis (`> 0.56` -> light wallpaper / dark MenuBar
/// ink, `<= 0.48` -> dark wallpaper / light MenuBar ink) to avoid boundary flicker.
#[inline]
pub fn next_light_wallpaper_top_for_luma(current_light_top: bool, mean_luma: f32) -> bool {
    if !mean_luma.is_finite() {
        return current_light_top;
    }
    if current_light_top {
        mean_luma > MENUBAR_LIGHT_LUMA_LOW
    } else {
        mean_luma > MENUBAR_LIGHT_LUMA_HIGH
    }
}

/// Pads any non-square straight-alpha RGBA8 buffer (`width != height`) centered onto a square
/// `max(width, height) x max(width, height)` fully transparent canvas at its exact 1:1 original
/// aspect ratio so square icon slots never distort or clip non-square icons.
pub fn pad_straight_rgba_to_square(width: u32, height: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || width == height || expected != Some(rgba.len()) {
        return (width, height, rgba);
    }

    let side = width.max(height);
    let side_usize = side as usize;
    let row_bytes = (width as usize) * 4;
    let offset_x = ((side - width) / 2) as usize;
    let offset_y = ((side - height) / 2) as usize;

    let mut canvas = vec![0u8; side_usize * side_usize * 4];
    for y in 0..height as usize {
        let src_start = y * row_bytes;
        let dst_start = ((y + offset_y) * side_usize + offset_x) * 4;
        canvas[dst_start..dst_start + row_bytes]
            .copy_from_slice(&rgba[src_start..src_start + row_bytes]);
    }
    (side, side, canvas)
}

fn set_mipmapped_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) {
    const MAX_MIP_SIDE: u32 = 8192;
    if width == 0 || height == 0 || width > MAX_MIP_SIDE || height > MAX_MIP_SIDE {
        pixels.set(width, height, rgba);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let cache = rune::ImageCache::new(Arc::new(move || {
        let _ = tx.send(());
    }));
    cache.rgba_into(pixels, width, height, rgba);
    let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
}

/// Loads straight-alpha sRGB RGBA8 bytes into a [`Pixels`] handle without padding non-square
/// textures, preserving native aspect ratio for center-cropped artwork and photos while still
/// generating GPU mipmaps. Returns `true` when `width > 0`, `height > 0`, and
/// `rgba.len() == width * height * 4`.
pub fn load_straight_rgba_unpadded(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) -> bool {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return false;
    }
    set_mipmapped_rgba(pixels, width, height, rgba);
    true
}

/// Loads straight-alpha sRGB RGBA8 bytes into a [`Pixels`] handle, normalizing any non-square
/// icon onto a centered `max(w, h) x max(w, h)` transparent square canvas at 1:1 aspect ratio.
/// Returns `true` when `width > 0`, `height > 0`, and `rgba.len() == width * height * 4`.
pub fn load_straight_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) -> bool {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return false;
    }
    let (sq_w, sq_h, sq_rgba) = pad_straight_rgba_to_square(width, height, rgba);
    set_mipmapped_rgba(pixels, sq_w, sq_h, sq_rgba);
    true
}

/// Builds the exact square-padded linear-premultiplied mip chain that
/// [`load_straight_rgba_synced`] feeds a [`MipmapIconHandle`], without touching any UI handle.
/// Mip generation costs milliseconds per icon, so callers run this on worker threads and later
/// wrap the cached payload via [`MipmapIconHandle::from_payload`] in O(1).
pub fn build_straight_rgba_mip_payload(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Option<Arc<MipmapIconPayload>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return None;
    }
    let (sq_w, sq_h, sq_rgba) = pad_straight_rgba_to_square(width, height, rgba);
    MipmapIconHandle::from_straight_rgba(sq_w, sq_h, &sq_rgba).snapshot()
}

/// Normalizes non-square straight-alpha sRGB `RGBA8` pixels onto a centered `1:1` square canvas
/// and uploads them into both Rune's [`Pixels`] handle and a GPU linear-premultiplied
/// [`MipmapIconHandle`].
pub fn load_straight_rgba_synced(
    pixels: &Pixels,
    gpu_icon: &MipmapIconHandle,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> bool {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(rgba.len()) {
        return false;
    }
    let (sq_w, sq_h, sq_rgba) = pad_straight_rgba_to_square(width, height, rgba);
    gpu_icon.set_straight_rgba(sq_w, sq_h, &sq_rgba);
    set_mipmapped_rgba(pixels, sq_w, sq_h, sq_rgba);
    true
}
