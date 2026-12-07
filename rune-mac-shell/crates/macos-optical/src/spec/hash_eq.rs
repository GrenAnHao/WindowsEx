use std::hash::{Hash, Hasher};

#[inline]
pub(super) fn f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0
    } else if v.is_nan() {
        f32::NAN.to_bits()
    } else {
        v.to_bits()
    }
}

#[inline]
pub(super) fn f32_eq(a: f32, b: f32) -> bool {
    f32_bits(a) == f32_bits(b)
}

#[inline]
pub(super) fn arr_eq<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
    a.iter().zip(b.iter()).all(|(&x, &y)| f32_eq(x, y))
}

#[inline]
pub(super) fn hash_f32<H: Hasher>(v: f32, state: &mut H) {
    f32_bits(v).hash(state);
}

#[inline]
pub(super) fn hash_arr<const N: usize, H: Hasher>(a: &[f32; N], state: &mut H) {
    for &v in a {
        hash_f32(v, state);
    }
}
