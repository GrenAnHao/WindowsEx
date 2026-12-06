/// Standard control-level asymptotic over-travel ceiling (`9%` of normalized track).
pub const RUBBER_BAND_CONTROL_LIMIT: f32 = 0.09;
/// Standard control-level rubber-band stiffness coefficient (`0.25` for Switch / Slider / Segmented).
pub const RUBBER_BAND_CONTROL_COEFF: f32 = 0.25;
/// Standard Apple UIScrollView / NSScrollView overscroll rubber-band coefficient (`0.55`).
pub const RUBBER_BAND_SCROLL_COEFF: f32 = 0.55;

/// Apple asymptotic rubber-band damping formula (`interactions.md` §0.3):
/// `rubber_band(over, limit, coeff) = (over * limit * coeff) / (limit + coeff * over)`.
///
/// Returns `0.0` for non-positive or non-finite inputs, and strictly approaches `limit` as `over -> +inf`.
#[inline]
pub fn rubber_band(over: f32, limit: f32, coeff: f32) -> f32 {
    if !over.is_finite()
        || !limit.is_finite()
        || !coeff.is_finite()
        || over <= 0.0
        || limit <= 0.0
        || coeff <= 0.0
    {
        0.0
    } else {
        (over * limit * coeff) / (limit + coeff * over)
    }
}

/// Applies symmetric [`rubber_band`] damping whenever `value` overshoots `[min, max]`.
#[inline]
pub fn rubber_band_signed(value: f32, min: f32, max: f32, limit: f32, coeff: f32) -> f32 {
    if value < min {
        min - rubber_band(min - value, limit, coeff)
    } else if value > max {
        max + rubber_band(value - max, limit, coeff)
    } else {
        value
    }
}
