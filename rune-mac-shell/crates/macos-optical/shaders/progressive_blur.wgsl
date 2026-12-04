// Non-invasive macOS 27 Progressive Blur (`Scroll Edge Effect - Soft`),
// Dual-Blur Sidebar (`Sidebars/BG`), and `VibrantBlend` pass (`progressive_blur.wgsl`).
// Prepended at pipeline build time with read-only `CLIP_WGSL`.

struct SlotFrameUniform {
    projection: vec4<f32>,
    rect: vec4<f32>,
    radii: vec4<f32>,
    clip: vec4<f32>,
    fade: vec4<u32>,
    param0: vec4<f32>,
    data: vec4<f32>,
};

struct ProgressiveBlurUniform {
    // ScrollEdgeSoft: [start_x_px, start_y_px, end_x_px, end_y_px]
    // SidebarDualBlur: [sat_tint_r, sat_tint_g, sat_tint_b, sat_alpha]
    // VibrantBlend: [src_r, src_g, src_b, src_a] (sRGB straight)
    axis_px: vec4<f32>,
    // ScrollEdgeSoft: [start_sigma_px, end_sigma_px, max_lod, screen_overlay_alpha]
    // SidebarDualBlur: [outer_sigma_px, inner_sigma_px, max_lod, lum_alpha]
    // VibrantBlend: [blend_mode_f32, presence, 0.0, 0.0]
    blur_range: vec4<f32>,
    // [viewport_w, viewport_h, pyramid_w, pyramid_h]
    dims: vec4<f32>,
    // [lum_tint_r, lum_tint_g, lum_tint_b, encoded flags]
    // flags: bit0=sidebar_dual, bit1=vibrant_blend, bit2=reduce_transparency,
    //        bit3=srgb_blend, bit4=dark_mode, bit5=has_pyramid
    tint_flags: vec4<f32>,
};

struct Level {
    w: vec4<f32>,
    region: vec4<f32>,
    map: vec4<f32>,
    place: vec4<f32>,
};

@group(0) @binding(0) var backdrop: texture_2d<f32>;
@group(0) @binding(1) var pyramid: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var<uniform> u: ProgressiveBlurUniform;
@group(0) @binding(4) var<uniform> lvl: Level;
@group(0) @binding(5) var<uniform> frame: SlotFrameUniform;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<f32>,
    @location(1) @interpolate(flat) radii: vec4<f32>,
    @location(2) @interpolate(flat) presence: f32,
    @location(3) @interpolate(flat) clip: vec4<f32>,
    @location(4) @interpolate(flat) fade: vec4<u32>,
};

fn decode_flags(v: f32) -> u32 {
    if (v >= 0.5) {
        return u32(v + 0.5);
    }
    return bitcast<u32>(v);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = frame.rect.xy - vec2<f32>(1.0) + corner * (frame.rect.zw + vec2<f32>(2.0));
    let size_px = frame.projection.zw;
    let local = p - frame.projection.xy;
    var o: VOut;
    o.pos = vec4<f32>(local.x / size_px.x * 2.0 - 1.0, 1.0 - local.y / size_px.y * 2.0, 0.0, 1.0);
    o.rect = frame.rect;
    o.radii = frame.radii;
    o.presence = clamp(frame.param0.x, 0.0, 1.0);
    o.clip = frame.clip;
    o.fade = frame.fade;
    return o;
}

// ---------- Color Space & All 11 W3C / Figma sRGB Blend Operators ----------

fn to_srgb_ch(x: f32) -> f32 {
    let c = max(x, 0.0);
    return select(1.055 * pow(c, 1.0 / 2.4) - 0.055, c * 12.92, c <= 0.0031308);
}
fn to_srgb3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_srgb_ch(c.r), to_srgb_ch(c.g), to_srgb_ch(c.b));
}
fn to_lin_ch(x: f32) -> f32 {
    let c = max(x, 0.0);
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}
fn to_lin3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_lin_ch(c.r), to_lin_ch(c.g), to_lin_ch(c.b));
}

fn lum_w3c(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.30, 0.59, 0.11));
}
fn sat_w3c(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}
fn clip_color(c_in: vec3<f32>) -> vec3<f32> {
    var c = c_in;
    let l = lum_w3c(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    if (n < 0.0) {
        c = vec3<f32>(l) + (c - vec3<f32>(l)) * (l / max(l - n, 1e-6));
    }
    if (x > 1.0) {
        c = vec3<f32>(l) + (c - vec3<f32>(l)) * ((1.0 - l) / max(x - l, 1e-6));
    }
    return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
}
fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    let d = l - lum_w3c(c);
    return clip_color(c + vec3<f32>(d));
}
fn set_sat(c_in: vec3<f32>, s: f32) -> vec3<f32> {
    let mn = min(c_in.r, min(c_in.g, c_in.b));
    let mx = max(c_in.r, max(c_in.g, c_in.b));
    let span = mx - mn;
    if (span <= 1e-6) {
        return vec3<f32>(0.0);
    }
    return (c_in - vec3<f32>(mn)) * (s / span);
}

fn blend_overlay_ch(b: f32, s: f32) -> f32 {
    return select(1.0 - 2.0 * (1.0 - b) * (1.0 - s), 2.0 * b * s, b <= 0.5);
}
fn blend_color_dodge_ch(b: f32, s: f32) -> f32 {
    if (b <= 0.0) { return 0.0; }
    if (s >= 1.0) { return 1.0; }
    return min(1.0, b / max(1.0 - s, 1e-5));
}

fn eval_blend_srgb(cb: vec3<f32>, cs: vec3<f32>, mode: u32) -> vec3<f32> {
    switch (mode) {
        case 1u: { return cb * cs; }                                                        // MULTIPLY
        case 2u: { return vec3<f32>(1.0) - (vec3<f32>(1.0) - cb) * (vec3<f32>(1.0) - cs); } // SCREEN
        case 3u: { return vec3<f32>(blend_overlay_ch(cb.r, cs.r), blend_overlay_ch(cb.g, cs.g), blend_overlay_ch(cb.b, cs.b)); }
        case 4u: { return min(cb, cs); }                                                    // DARKEN
        case 5u: { return max(cb, cs); }                                                    // LIGHTEN
        case 6u: { return vec3<f32>(blend_color_dodge_ch(cb.r, cs.r), blend_color_dodge_ch(cb.g, cs.g), blend_color_dodge_ch(cb.b, cs.b)); }
        case 7u: { return max(cb + cs - vec3<f32>(1.0), vec3<f32>(0.0)); }                  // LINEAR_BURN
        case 8u: { return min(cb + cs, vec3<f32>(1.0)); }                                   // LINEAR_DODGE (PLUS_LIGHTER)
        case 9u: { return set_lum(cb, lum_w3c(cs)); }                                       // LUMINOSITY
        case 10u: { return set_lum(set_sat(cb, sat_w3c(cs)), lum_w3c(cb)); }                // SATURATION
        default: { return cs; }                                                             // NORMAL
    }
}

fn apply_blend_srgba(base: vec4<f32>, cs: vec3<f32>, a_s_in: f32, mode: u32) -> vec4<f32> {
    let a_s = clamp(a_s_in, 0.0, 1.0);
    if (a_s <= 0.0) { return base; }
    let a_b = clamp(base.a, 0.0, 1.0);
    let a_o = a_s + a_b * (1.0 - a_s);
    if (a_o <= 1e-5) { return vec4<f32>(0.0); }
    let blended = eval_blend_srgb(base.rgb, cs, mode);
    let pm = a_s * (1.0 - a_b) * cs
        + a_s * a_b * blended
        + (1.0 - a_s) * a_b * base.rgb;
    return vec4<f32>(clamp(pm / a_o, vec3<f32>(0.0), vec3<f32>(1.0)), a_o);
}

fn decode_texel_srgb(raw: vec4<f32>, srgb_blend: bool) -> vec4<f32> {
    let a = clamp(raw.a, 0.0, 1.0);
    let straight = select(vec3<f32>(0.0), clamp(raw.rgb / max(a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0)), a > 1e-5);
    let rgb = select(to_srgb3(straight), straight, srgb_blend);
    return vec4<f32>(rgb, a);
}

// Cubic B-spline 4-tap sample on one mip level of `pyramid`, clamped inside `lvl.region`.
fn bspline_mip(uv: vec2<f32>, lod: f32) -> vec4<f32> {
    let dim = max(vec2<f32>(textureDimensions(pyramid, i32(lod))), vec2<f32>(1.0));
    let lo = lvl.region.xy;
    let hi = lvl.region.zw;
    let st = uv * dim - 0.5;
    let idx = floor(st);
    let f = st - idx;
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) * (1.0 / 6.0);
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) * (1.0 / 6.0);
    let w2 = (1.0 + 3.0 * f + 3.0 * f * f - 3.0 * f * f * f) * (1.0 / 6.0);
    let w3 = f * f * f * (1.0 / 6.0);
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = clamp((idx + vec2<f32>(-1.0) + w1 / max(g0, vec2<f32>(1e-5)) + 0.5) / dim, lo, hi);
    let h1 = clamp((idx + vec2<f32>(1.0) + w3 / max(g1, vec2<f32>(1e-5)) + 0.5) / dim, lo, hi);
    let a = textureSampleLevel(pyramid, smp, vec2<f32>(h0.x, h0.y), lod);
    let b = textureSampleLevel(pyramid, smp, vec2<f32>(h1.x, h0.y), lod);
    let c = textureSampleLevel(pyramid, smp, vec2<f32>(h0.x, h1.y), lod);
    let d = textureSampleLevel(pyramid, smp, vec2<f32>(h1.x, h1.y), lod);
    return g0.y * (g0.x * a + g1.x * b) + g1.y * (g0.x * c + g1.x * d);
}

fn sample_pyramid_sigma(p_px: vec2<f32>, sigma_px: f32, max_lod: f32, srgb_blend: bool) -> vec4<f32> {
    let sharp_uv = clamp(p_px / max(u.dims.xy, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let sharp = decode_texel_srgb(textureSampleLevel(backdrop, smp, sharp_uv, 0.0), srgb_blend);
    if (sigma_px <= 0.01) {
        return sharp;
    }
    let pyr_uv = clamp((p_px - lvl.place.xy) / max(lvl.place.zw, vec2<f32>(1.0)), lvl.region.xy, lvl.region.zw);
    let lod = clamp(log2(max(sigma_px, 1.58) / 1.58), 0.0, max_lod);
    let l0 = floor(lod);
    let l1 = min(l0 + 1.0, max_lod);
    let raw0 = bspline_mip(pyr_uv, l0);
    let raw1 = bspline_mip(pyr_uv, l1);
    let raw = mix(raw0, raw1, lod - l0);
    let blurred_srgba = decode_texel_srgb(raw, srgb_blend);
    let k = smoothstep(0.0, 1.58, sigma_px);
    return mix(sharp, blurred_srgba, k);
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + frame.projection.xy;
    let clip_a = clip_alpha_stops(p, in.clip, in.fade, frame.param0.zw);
    if (clip_a <= 0.0) { discard; }

    let half = in.rect.zw * 0.5;
    let d = sd_rounded(p - (in.rect.xy + half), half, in.radii);
    let shape_cov = clamp(0.5 - d, 0.0, 1.0) * in.presence * clip_a;
    if (shape_cov <= 0.0) { discard; }

    let flags = decode_flags(u.tint_flags.w);
    let mode_bits = flags & 3u;
    let reduce_trans = (flags & 4u) != 0u;
    let srgb_blend = (flags & 8u) != 0u;
    let dark_mode = (flags & 16u) != 0u;
    let has_pyramid = (flags & 32u) != 0u;

    // Mode 2: MARK_VIBRANT_BLEND — crisp rounded-rect W3C/Figma sRGB backdrop blend.
    if (mode_bits == 2u) {
        let src = u.axis_px;
        let a_s = clamp(src.a, 0.0, 1.0) * shape_cov;
        if (a_s <= 0.0) { discard; }
        if (reduce_trans) {
            let out_rgb = select(to_lin3(src.rgb), src.rgb, srgb_blend);
            return vec4<f32>(out_rgb * a_s, a_s);
        }
        let uv = clamp(p / max(u.dims.xy, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        let bd = decode_texel_srgb(textureSampleLevel(backdrop, smp, uv, 0.0), srgb_blend);
        let blended = eval_blend_srgb(bd.rgb, src.rgb, u32(u.blur_range.x + 0.5));
        // Exact W3C Porter-Duff compositing for both opaque (a_b = 1) and transparent (a_b < 1) surfaces.
        let comp_srgb = mix(src.rgb, blended, bd.a);
        let out_rgb = select(to_lin3(comp_srgb), comp_srgb, srgb_blend);
        return vec4<f32>(out_rgb * a_s, a_s);
    }

    // Mode 1: Sidebars/BG — dual blur (r=80 + r=120) + LUMINOSITY + SATURATION.
    if (mode_bits == 1u) {
        if (reduce_trans) {
            let fallback = select(vec3<f32>(0.93, 0.94, 0.96), vec3<f32>(0.13, 0.14, 0.16), dark_mode);
            let lum_tint = u.tint_flags.xyz;
            let use_tint = (lum_tint.r + lum_tint.g + lum_tint.b) > 0.001;
            let matte = select(fallback, lum_tint, use_tint);
            let a = 0.98 * shape_cov;
            let out_rgb = select(to_lin3(matte), matte, srgb_blend);
            return vec4<f32>(out_rgb * a, a);
        }
        let max_lod = u.blur_range.z;
        var col: vec4<f32>;
        if (has_pyramid) {
            let c_outer = sample_pyramid_sigma(p, u.blur_range.x, max_lod, srgb_blend);
            let c_inner = sample_pyramid_sigma(p, u.blur_range.y, max_lod, srgb_blend);
            let c_lum = apply_blend_srgba(c_inner, u.tint_flags.xyz, 1.0, 9u);
            col = mix(c_outer, c_lum, clamp(u.blur_range.w, 0.0, 1.0));
        } else {
            let uv = clamp(p / max(u.dims.xy, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
            let bd = decode_texel_srgb(textureSampleLevel(backdrop, smp, uv, 0.0), srgb_blend);
            col = apply_blend_srgba(bd, u.tint_flags.xyz, clamp(u.blur_range.w, 0.0, 1.0), 9u);
        }
        if (u.axis_px.w > 0.0) {
            col = apply_blend_srgba(col, u.axis_px.xyz, u.axis_px.w, 10u);
        }
        let out_rgb = select(to_lin3(col.rgb), col.rgb, srgb_blend);
        let out_a = col.a * shape_cov;
        return vec4<f32>(out_rgb * out_a, out_a);
    }

    // Mode 0: Scroll Edge Effect - Soft (`4363:18554`) linear progressive blur + r=100 SCREEN overlay.
    let axis_start = u.axis_px.xy;
    let axis_vec = u.axis_px.zw - axis_start;
    let axis_len2 = max(dot(axis_vec, axis_vec), 1.0);
    let prog = clamp(dot(p - axis_start, axis_vec) / axis_len2, 0.0, 1.0);

    if (reduce_trans) {
        let matte = select(vec3<f32>(0.96, 0.96, 0.97), vec3<f32>(0.15, 0.15, 0.17), dark_mode);
        let a = prog * 0.96 * shape_cov;
        let out_rgb = select(to_lin3(matte), matte, srgb_blend);
        return vec4<f32>(out_rgb * a, a);
    }

    let sigma = mix(u.blur_range.x, u.blur_range.y, prog);
    let max_lod = u.blur_range.z;
    var col: vec4<f32>;
    if (has_pyramid) {
        col = sample_pyramid_sigma(p, sigma, max_lod, srgb_blend);
        let screen_a = u.blur_range.w * prog;
        if (screen_a > 0.0) {
            // r=100 soft glow overlay (`lod` up to `max_lod`) blended via W3C SCREEN.
            let glow = sample_pyramid_sigma(p, max(sigma * 5.0, 50.0), max_lod, srgb_blend);
            col = apply_blend_srgba(col, glow.rgb, screen_a * glow.a, 2u);
        }
    } else {
        let uv = clamp(p / max(u.dims.xy, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        col = decode_texel_srgb(textureSampleLevel(backdrop, smp, uv, 0.0), srgb_blend);
    }

    let out_rgb = select(to_lin3(col.rgb), col.rgb, srgb_blend);
    let out_a = col.a * shape_cov;
    return vec4<f32>(out_rgb * out_a, out_a);
}
