use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

static NEXT_ICON_ID: AtomicU64 = AtomicU64::new(1);

/// IEC 61966-2-1 sRGB `[0, 1]` -> linear light `[0, 1]`.
#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 linear light `[0, 1]` -> sRGB `[0, 1]`.
#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// One mipmap level ready for upload into `wgpu::TextureFormat::Rgba8UnormSrgb` with
/// `BlendState::PREMULTIPLIED_ALPHA_BLENDING`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    /// Premultiplied linear RGB converted back to sRGB bytes (`[r_pm_srgb, g_pm_srgb, b_pm_srgb, a]`).
    pub pixels: Vec<u8>,
}

/// Full linear-premultiplied mipmap chain produced from a straight-alpha sRGB RGBA8 icon bitmap.
#[derive(Clone, Debug)]
pub struct MipmapIconPayload {
    pub width: u32,
    pub height: u32,
    pub mips: Vec<MipLevel>,
    pub generation: u64,
}

#[derive(Default)]
pub(crate) struct MipmapIconState {
    pub(crate) payload: Option<Arc<MipmapIconPayload>>,
    pub(crate) generation: u64,
    content_hash: Option<blake3::Hash>,
    last_dims: (u32, u32),
}

/// Stable GPU icon handle shared across `shell-ui`, `shell-app`, and `macos-optical`.
///
/// Cloning is O(1) (`Arc`) and GPU texture caches store a [`Weak`] reference to the inner state,
/// automatically evicting VRAM textures on the next frame once all handles for an icon are dropped.
#[derive(Clone)]
pub struct MipmapIconHandle {
    id: u64,
    inner: Arc<Mutex<MipmapIconState>>,
}

impl Default for MipmapIconHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl MipmapIconHandle {
    /// Creates an empty handle ready to be populated via [`Self::set_straight_rgba`].
    pub fn new() -> Self {
        Self {
            id: NEXT_ICON_ID.fetch_add(1, Ordering::Relaxed),
            inner: Arc::new(Mutex::new(MipmapIconState::default())),
        }
    }

    /// Creates a handle initialized immediately with a linear-premultiplied mipmap chain.
    pub fn from_straight_rgba(width: u32, height: u32, straight_srgb_rgba: &[u8]) -> Self {
        let handle = Self::new();
        handle.set_straight_rgba(width, height, straight_srgb_rgba);
        handle
    }

    /// Wraps an already-built mipmap chain in a fresh handle (new [`Self::id`]) in O(1), so callers
    /// can keep CPU mips cached across sessions while GPU textures keyed by the handle are still
    /// released once every clone of this handle drops.
    pub fn from_payload(payload: Arc<MipmapIconPayload>) -> Self {
        let handle = Self::new();
        {
            let mut st = handle.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.generation = payload.generation.max(1);
            st.last_dims = (payload.width, payload.height);
            st.payload = Some(payload);
        }
        handle
    }

    /// Replaces this handle's pixels with a fresh linear-light premultiplied mipmap chain derived
    /// from straight-alpha sRGB `RGBA8` input (`256 -> 128 -> 64 -> ... -> 1`).
    pub fn set_straight_rgba(&self, width: u32, height: u32, straight_srgb_rgba: &[u8]) {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(straight_srgb_rgba.len()) {
            self.clear();
            return;
        }
        let hash = blake3::hash(straight_srgb_rgba);
        {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.last_dims == (width, height) && st.content_hash == Some(hash) {
                return;
            }
        }
        let mips = build_linear_premul_mipmaps(width, height, straight_srgb_rgba);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.generation = st.generation.wrapping_add(1).max(1);
        let generation = st.generation;
        st.last_dims = (width, height);
        st.content_hash = Some(hash);
        st.payload = if mips.is_empty() {
            None
        } else {
            Some(Arc::new(MipmapIconPayload {
                width,
                height,
                mips,
                generation,
            }))
        };
    }

    /// Clears all pixel data and advances `generation` so GPU caches release stale contents.
    pub fn clear(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.payload.is_some() {
            st.generation = st.generation.wrapping_add(1).max(1);
            st.payload = None;
            st.content_hash = None;
            st.last_dims = (0, 0);
        }
    }

    /// Returns this handle's unique numeric identifier across frames.
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Returns the monotonic mutation counter (`0` if empty on creation).
    pub fn generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    /// Returns the current mipmap payload if populated.
    pub fn snapshot(&self) -> Option<Arc<MipmapIconPayload>> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .payload
            .clone()
    }

    #[inline]
    pub(crate) fn downgrade(&self) -> Weak<Mutex<MipmapIconState>> {
        Arc::downgrade(&self.inner)
    }
}

impl PartialEq for MipmapIconHandle {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for MipmapIconHandle {}

impl Hash for MipmapIconHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl fmt::Debug for MipmapIconHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MipmapIconHandle")
            .field("id", &self.id)
            .finish()
    }
}

#[inline]
fn encode_premul_srgb_u8(val: f32, a_q: f32) -> u8 {
    let mut u = (linear_to_srgb(val.clamp(0.0, a_q)) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    // Keep decoded linear RGB within 1 LSB (`<= a_q + 1/255`) when alpha & sRGB round in opposite directions.
    while u > 0 && srgb_to_linear(f32::from(u) / 255.0) > a_q + (1.0 / 255.0) {
        u -= 1;
    }
    u
}

#[inline]
fn encode_premul_linear_to_srgb_bytes(lin: &[[f32; 4]]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(lin.len() * 4);
    for &[r, g, b, a] in lin {
        let a_u8 = (a.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
        if a_u8 == 0 {
            bytes.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let a_q = f32::from(a_u8) / 255.0;
            let r_u8 = encode_premul_srgb_u8(r, a_q);
            let g_u8 = encode_premul_srgb_u8(g, a_q);
            let b_u8 = encode_premul_srgb_u8(b, a_q);
            bytes.extend_from_slice(&[r_u8, g_u8, b_u8, a_u8]);
        }
    }
    bytes
}

#[inline]
fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let px = std::f32::consts::PI * x;
        px.sin() / px
    }
}

#[inline]
fn lanczos3(x: f32) -> f32 {
    if x.abs() >= 3.0 {
        0.0
    } else {
        sinc(x) * sinc(x / 3.0)
    }
}

const LANCZOS_TAPS: usize = 12;

fn lanczos3_halving_weights() -> [f32; LANCZOS_TAPS] {
    let mut w = [0.0f32; LANCZOS_TAPS];
    let mut sum = 0.0f32;
    for (idx, slot) in w.iter_mut().enumerate() {
        let dt = idx as isize - 5; // -5..=6 around source coord `2*i + 1.0`
        let d = dt as f32 - 0.5;
        let k = lanczos3(d * 0.5);
        *slot = k;
        sum += k;
    }
    let inv = if sum.abs() > 1e-6 { 1.0 / sum } else { 1.0 };
    for slot in &mut w {
        *slot *= inv;
    }
    w
}

fn downsample_linear_premul(src: &[[f32; 4]], sw: u32, sh: u32) -> (u32, u32, Vec<[f32; 4]>) {
    let nw = (sw / 2).max(1);
    let nh = (sh / 2).max(1);
    let sw_u = sw as usize;
    let sh_u = sh as usize;
    let nw_u = nw as usize;
    let nh_u = nh as usize;
    let mut dst = vec![[0.0f32; 4]; nw_u * nh_u];

    if sw == nw * 2 && sh == nh * 2 {
        // Separable 2:1 Lanczos3 halving filter in premultiplied linear space
        // (`|j + 0.5 - (2*i + 1.0)| < 6.0`, i.e., `j in 2*i - 5 ..= 2*i + 6`),
        // clamped after 2D filtering so `[0, a]` premul invariants stay exact without ringing halos.
        let weights = lanczos3_halving_weights();
        let sw_i = sw as isize;
        let sh_i = sh as isize;

        let mut horiz = vec![[0.0f32; 4]; nw_u * sh_u];
        for y in 0..sh_u {
            let src_row = y * sw_u;
            let h_row = y * nw_u;
            for nx in 0..nw_u {
                let base_x = (nx * 2) as isize;
                let mut acc = [0.0f32; 4];
                for (tap_i, &w) in weights.iter().enumerate() {
                    let sx = (base_x + tap_i as isize - 5).clamp(0, sw_i - 1) as usize;
                    let p = src[src_row + sx];
                    acc[0] += p[0] * w;
                    acc[1] += p[1] * w;
                    acc[2] += p[2] * w;
                    acc[3] += p[3] * w;
                }
                horiz[h_row + nx] = acc;
            }
        }

        for ny in 0..nh_u {
            let base_y = (ny * 2) as isize;
            let dst_row = ny * nw_u;
            for nx in 0..nw_u {
                let mut acc = [0.0f32; 4];
                for (tap_i, &w) in weights.iter().enumerate() {
                    let sy = (base_y + tap_i as isize - 5).clamp(0, sh_i - 1) as usize;
                    let p = horiz[sy * nw_u + nx];
                    acc[0] += p[0] * w;
                    acc[1] += p[1] * w;
                    acc[2] += p[2] * w;
                    acc[3] += p[3] * w;
                }
                let a = acc[3].clamp(0.0, 1.0);
                dst[dst_row + nx] = [
                    acc[0].clamp(0.0, a),
                    acc[1].clamp(0.0, a),
                    acc[2].clamp(0.0, a),
                    a,
                ];
            }
        }
        return (nw, nh, dst);
    }

    let scale_x = sw as f32 / nw as f32;
    let scale_y = sh as f32 / nh as f32;
    for ny in 0..nh_u {
        let sy0_f = ny as f32 * scale_y;
        let sy1_f = (ny as f32 + 1.0) * scale_y;
        let iy0 = (sy0_f.floor() as usize).min(sh_u - 1);
        let iy1 = ((sy1_f.ceil() as usize).max(iy0 + 1)).min(sh_u);
        for nx in 0..nw_u {
            let sx0_f = nx as f32 * scale_x;
            let sx1_f = (nx as f32 + 1.0) * scale_x;
            let ix0 = (sx0_f.floor() as usize).min(sw_u - 1);
            let ix1 = ((sx1_f.ceil() as usize).max(ix0 + 1)).min(sw_u);
            let mut acc = [0.0f32; 4];
            let mut w_sum = 0.0f32;
            for sy in iy0..iy1 {
                let wy = (sy1_f.min(sy as f32 + 1.0) - sy0_f.max(sy as f32)).max(0.0);
                let row = sy * sw_u;
                for sx in ix0..ix1 {
                    let wx = (sx1_f.min(sx as f32 + 1.0) - sx0_f.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    let p = src[row + sx];
                    acc[0] += p[0] * w;
                    acc[1] += p[1] * w;
                    acc[2] += p[2] * w;
                    acc[3] += p[3] * w;
                    w_sum += w;
                }
            }
            let inv = if w_sum > 1e-6 { 1.0 / w_sum } else { 1.0 };
            dst[ny * nw_u + nx] = [
                acc[0] * inv,
                acc[1] * inv,
                acc[2] * inv,
                acc[3] * inv,
            ];
        }
    }
    (nw, nh, dst)
}

/// Generates a complete linear-light premultiplied mipmap chain (`N -> N/2 -> ... -> 1`) via
/// separable Lanczos3 halving from straight-alpha sRGB `RGBA8` pixels.
///
/// Filtering executes strictly in premultiplied linear RGBA (`srgb_to_linear(rgb) * a`) with
/// `[0, a]` clamping before encoding back to sRGB bytes for `wgpu::TextureFormat::Rgba8UnormSrgb`,
/// preserving crisp high-frequency strokes without black-fringe halos or ringing.
pub fn build_linear_premul_mipmaps(
    width: u32,
    height: u32,
    straight_srgb_rgba: &[u8],
) -> Vec<MipLevel> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    if width == 0 || height == 0 || expected != Some(straight_srgb_rgba.len()) {
        return Vec::new();
    }

    let pixel_count = (width as usize) * (height as usize);
    let mut cur_lin = Vec::with_capacity(pixel_count);
    for &[r, g, b, a] in straight_srgb_rgba.as_chunks::<4>().0 {
        if a == 0 {
            cur_lin.push([0.0; 4]);
        } else {
            let alpha = f32::from(a) / 255.0;
            cur_lin.push([
                srgb_to_linear(f32::from(r) / 255.0) * alpha,
                srgb_to_linear(f32::from(g) / 255.0) * alpha,
                srgb_to_linear(f32::from(b) / 255.0) * alpha,
                alpha,
            ]);
        }
    }

    let mut cur_w = width;
    let mut cur_h = height;
    let mut mips = Vec::with_capacity(10);
    loop {
        mips.push(MipLevel {
            width: cur_w,
            height: cur_h,
            pixels: encode_premul_linear_to_srgb_bytes(&cur_lin),
        });
        if cur_w == 1 && cur_h == 1 {
            break;
        }
        let (nw, nh, next_lin) = downsample_linear_premul(&cur_lin, cur_w, cur_h);
        cur_w = nw;
        cur_h = nh;
        cur_lin = next_lin;
    }
    mips
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_payload_reuses_cpu_mips_under_a_fresh_handle_id() {
        let src = vec![200u8; 16 * 16 * 4];
        let built = MipmapIconHandle::from_straight_rgba(16, 16, &src);
        let payload = built.snapshot().expect("16x16 icon builds mips");

        let reused = MipmapIconHandle::from_payload(Arc::clone(&payload));
        assert_ne!(reused.id(), built.id(), "GPU caches key textures by handle id");
        assert!(reused.generation() >= 1, "view only draws handles with generation > 0");
        let shared = reused.snapshot().expect("payload carried over");
        assert!(Arc::ptr_eq(&shared, &payload), "CPU mips must be shared, not rebuilt");
    }

    #[test]
    fn linear_premul_mipmaps_have_at_least_five_levels_and_zero_black_fringe() {
        let size = 256u32;
        let mut src = vec![0u8; (size * size * 4) as usize];
        let half = size as f32 * 0.5;
        let r = 104.0f32;
        for y in 0..size {
            for x in 0..size {
                let px = x as f32 + 0.5 - half;
                let py = y as f32 + 0.5 - half;
                let ux = (px.abs() / r).powf(4.0);
                let uy = (py.abs() / r).powf(4.0);
                if ux + uy <= 1.0 {
                    let i = ((y * size + x) * 4) as usize;
                    src[i] = 255;
                    src[i + 1] = 255;
                    src[i + 2] = 255;
                    src[i + 3] = 255;
                }
            }
        }

        let mips = build_linear_premul_mipmaps(size, size, &src);
        assert!(
            mips.len() >= 5,
            "expected full mipmap chain (>= 5 levels for 256px), got {}",
            mips.len()
        );
        assert_eq!((mips[0].width, mips[0].height), (256, 256));
        assert_eq!((mips[1].width, mips[1].height), (128, 128));
        assert_eq!((mips[2].width, mips[2].height), (64, 64));
        assert_eq!((mips[3].width, mips[3].height), (32, 32));
        assert_eq!((mips[4].width, mips[4].height), (16, 16));

        let mut inspected_semi = 0usize;
        for lvl in &mips[1..=4] {
            for &[r_u8, g_u8, b_u8, a_u8] in lvl.pixels.as_chunks::<4>().0 {
                if a_u8 == 0 {
                    assert_eq!([r_u8, g_u8, b_u8], [0, 0, 0]);
                } else if (10..=245).contains(&a_u8) {
                    inspected_semi += 1;
                    let lin_a = f32::from(a_u8) / 255.0;
                    let eff_r = srgb_to_linear(f32::from(r_u8) / 255.0) / lin_a;
                    let eff_g = srgb_to_linear(f32::from(g_u8) / 255.0) / lin_a;
                    let eff_b = srgb_to_linear(f32::from(b_u8) / 255.0) / lin_a;
                    assert!(
                        eff_r >= 0.94 && eff_g >= 0.94 && eff_b >= 0.94,
                        "semi-transparent boundary of white tile suffered dark premul bleed: rgba=({r_u8},{g_u8},{b_u8},{a_u8}) -> eff=({eff_r:.3},{eff_g:.3},{eff_b:.3})"
                    );
                    assert!(
                        r_u8 > a_u8 && g_u8 > a_u8 && b_u8 > a_u8,
                        "sRGB-encoded premul white channel must exceed linear alpha byte: rgba=({r_u8},{g_u8},{b_u8},{a_u8})"
                    );
                }
            }
        }
        assert!(inspected_semi > 0, "expected semi-transparent downsampled border pixels");
    }

    #[test]
    fn lanczos_mips_are_sharper_than_box_on_stripes() {
        let size = 256u32;
        let mut src = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let is_white = ((x + 1) / 4).is_multiple_of(2);
                let v = if is_white { 255u8 } else { 0u8 };
                let i = ((y * size + x) * 4) as usize;
                src[i] = v;
                src[i + 1] = v;
                src[i + 2] = v;
                src[i + 3] = 255;
            }
        }

        let mips = build_linear_premul_mipmaps(size, size, &src);
        let mip1 = &mips[1];
        assert_eq!((mip1.width, mip1.height), (128, 128));

        let mid_y = 64usize;
        let mut min_lin = f32::INFINITY;
        let mut max_lin = f32::NEG_INFINITY;
        for nx in 0..128usize {
            let r = mip1.pixels[(mid_y * 128 + nx) * 4];
            let l = srgb_to_linear(f32::from(r) / 255.0);
            min_lin = min_lin.min(l);
            max_lin = max_lin.max(l);
        }
        let lanczos_contrast = max_lin - min_lin;

        let mut box_min = f32::INFINITY;
        let mut box_max = f32::NEG_INFINITY;
        for nx in 0..128u32 {
            let v0 = if ((2 * nx + 1) / 4).is_multiple_of(2) {
                1.0f32
            } else {
                0.0f32
            };
            let v1 = if ((2 * nx + 2) / 4).is_multiple_of(2) {
                1.0f32
            } else {
                0.0f32
            };
            let b = 0.5 * (v0 + v1);
            box_min = box_min.min(b);
            box_max = box_max.max(b);
        }
        let box_contrast = box_max - box_min;

        assert!(
            lanczos_contrast >= box_contrast - 1e-4 && lanczos_contrast >= 0.85,
            "Lanczos mip 1 contrast={lanczos_contrast:.4} must stay >= box ({box_contrast:.4}) and >= 0.85"
        );
    }

    #[test]
    fn lanczos_mips_never_overshoot_premul_bounds() {
        let size = 256u32;
        let mut src = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let in_white = (16..240).contains(&x) && (16..240).contains(&y);
                let in_black = (80..176).contains(&x) && (80..176).contains(&y);
                let i = ((y * size + x) * 4) as usize;
                if in_black {
                    src[i] = 0;
                    src[i + 1] = 0;
                    src[i + 2] = 0;
                    src[i + 3] = 255;
                } else if in_white {
                    src[i] = 255;
                    src[i + 1] = 255;
                    src[i + 2] = 255;
                    src[i + 3] = 255;
                }
            }
        }

        let mips = build_linear_premul_mipmaps(size, size, &src);
        assert!(mips.len() >= 5);
        for (level, mip) in mips.iter().enumerate().skip(1) {
            for &[r_u8, g_u8, b_u8, a_u8] in mip.pixels.as_chunks::<4>().0 {
                let a = f32::from(a_u8) / 255.0;
                assert!((0.0..=1.0).contains(&a), "mip {level}: alpha out of [0,1]");
                for ch_u8 in [r_u8, g_u8, b_u8] {
                    let ch = srgb_to_linear(f32::from(ch_u8) / 255.0);
                    assert!(
                        (0.0..=1.0).contains(&ch) && ch <= a + 1.0 / 255.0,
                        "mip {level}: linear ch={ch:.5} exceeds premul bound a={a:.5}"
                    );
                }
            }
        }
    }
}
