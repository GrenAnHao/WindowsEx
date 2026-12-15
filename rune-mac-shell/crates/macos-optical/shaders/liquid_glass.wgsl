// Non-invasive macOS 27 Liquid Glass composite pass (`liquid_glass.wgsl`).
// Prepended at pipeline build time with read-only `CLIP_WGSL`
// (`CONTINUOUS_K`, `sd_continuous`, `sd_rounded`, `clip_alpha_stops`).

struct SlotFrameUniform {
    projection: vec4<f32>,
    rect: vec4<f32>,
    radii: vec4<f32>,
    clip: vec4<f32>,
    fade: vec4<u32>,
    param0: vec4<f32>,
    data: vec4<f32>,
};

struct LiquidGlassUniform {
    rect_px: vec4<f32>,          // x, y, w, h (device px)
    radii_px: vec4<f32>,         // tl, tr, br, bl (device px, positive)
    shape_params: vec4<f32>,     // corner_smoothing, scale, frost_radius_pt, presence
    optics: vec4<f32>,           // refraction, depth_pt, dispersion, splay
    light_shadow: vec4<f32>,     // light_angle_rad, light_intensity, hollow_off_y_pt, hollow_blur_pt
    pyramid_place: vec4<f32>,    // origin_x, origin_y, extent_w, extent_h (device px)
    viewport_flags: vec4<f32>,   // vw, vh, srgb_blend, encoded flags
    base_fill0_rgba: vec4<f32>,
    base_fill1_rgba: vec4<f32>,
    base_fill2_rgba: vec4<f32>,
    blend_modes: vec4<u32>,      // mode0, mode1, mode2, stroke_mode
    inner0_geom: vec4<f32>,      // off_y_pt, blur_r_pt, spread_pt, blend_mode
    inner0_rgba: vec4<f32>,
    inner1_geom: vec4<f32>,      // off_y_pt, blur_r_pt, spread_pt, blend_mode
    inner1_rgba: vec4<f32>,
    stroke_cartouche: vec4<f32>, // stroke_w_pt, stroke_a, cartouche_edge, cartouche_offset_pt
    phys_geom: vec4<f32>,        // bezel_width_pt, glass_thickness_pt, ior, dispersion
    phys_surf: vec4<f32>,        // lip_mix, frost_mix, tint_alpha, squircle_n
    phys_spec: vec4<f32>,        // specular_opacity, specular_falloff, specular_saturation, opposite_rim_gain
    phys_meta: vec4<f32>,        // profile_mode, jelly_sx, jelly_sy, jelly_shear
};

@group(0) @binding(0) var backdrop: texture_2d<f32>;
@group(0) @binding(1) var blurred: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var<uniform> u: LiquidGlassUniform;
@group(0) @binding(4) var<uniform> frame: SlotFrameUniform;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) clip: vec4<f32>,
    @location(1) @interpolate(flat) fade: vec4<u32>,
};

fn decode_flags(v: f32) -> u32 {
    if (v >= 0.5) {
        return u32(v + 0.5);
    }
    return bitcast<u32>(v);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    let flags = decode_flags(u.viewport_flags.w);
    let hollow_pad = select(0.0, abs(u.light_shadow.z) + u.light_shadow.w * 2.5 + 2.0, (flags & 8u) != 0u);
    let drop_pad = select(0.0, min(abs(u.light_shadow.z) + u.light_shadow.w * 1.5 + 4.0, 72.0), (flags & 256u) != 0u);
    let cartouche_pad = select(0.0, 18.0, (flags & 16u) != 0u);
    let jelly_active = (flags & 512u) != 0u && (max(u.phys_meta.y, u.phys_meta.z) > 1.001 || abs(u.phys_meta.w) > 0.001);
    let jelly_pad = select(
        0.0,
        min(max(max(u.phys_meta.y, u.phys_meta.z) - 1.0, 0.0) * 32.0 + abs(u.phys_meta.w) * 24.0, 24.0),
        jelly_active,
    );
    let pad = max(max(max(max(hollow_pad, drop_pad), cartouche_pad), jelly_pad) * u.shape_params.y, 2.0);
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = u.rect_px.xy - vec2<f32>(pad) + corner * (u.rect_px.zw + vec2<f32>(pad * 2.0));
    let size_px = frame.projection.zw;
    let local = p - frame.projection.xy;
    var o: VOut;
    o.pos = vec4<f32>(local.x / size_px.x * 2.0 - 1.0, 1.0 - local.y / size_px.y * 2.0, 0.0, 1.0);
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

// Perceptual OKLab / OKLCH optical caustic helpers (hue-preserving lightness + chroma boost for
// physical Liquid Glass Fresnel and dual-lobe directional Glare, inspired by liquid-glass-studio).
fn srgb_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let lin = to_lin3(c);
    let l = 0.4122214708 * lin.r + 0.5363325363 * lin.g + 0.0514459929 * lin.b;
    let m = 0.2119034982 * lin.r + 0.6806995451 * lin.g + 0.1073969566 * lin.b;
    let s = 0.0883024619 * lin.r + 0.2817188376 * lin.g + 0.6299787005 * lin.b;
    let l_ = pow(max(l, 0.0), 1.0 / 3.0);
    let m_ = pow(max(m, 0.0), 1.0 / 3.0);
    let s_ = pow(max(s, 0.0), 1.0 / 3.0);
    return vec3<f32>(
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    );
}
fn oklab_to_srgb(lab: vec3<f32>) -> vec3<f32> {
    let l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    let lin = vec3<f32>(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
       -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
       -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    );
    return to_srgb3(clamp(lin, vec3<f32>(0.0), vec3<f32>(1.0)));
}
fn oklch_boost_srgb(c: vec3<f32>, dl: f32, chroma_gain: f32) -> vec3<f32> {
    let lab = srgb_to_oklab(c);
    let l_out = clamp(lab.x + dl, 0.0, 1.0);
    let ch = lab.yz * (1.0 + chroma_gain);
    return oklab_to_srgb(vec3<f32>(l_out, ch));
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
    // Attenuate W3C saturation boost on near-neutral pixels (`1/255 ≈ 0.0039`) so 1-LSB dark-gray
    // quantization deltas never explode 255x into royal-blue/purple chroma noise.
    let eff_s = mix(span, s, smoothstep(0.004, 0.06, span));
    return (c_in - vec3<f32>(mn)) * (eff_s / span);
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

// ---------- Parameterized Figma cornerSmoothing SDF & Popover Cartouche UNION ----------

fn sd_squircle_ln(p: vec2<f32>, half: vec2<f32>, e: f32, n: f32) -> f32 {
    let q = half - abs(p);
    let v = vec2<f32>(e) - q;
    if (v.x <= 0.0 || v.y <= 0.0) { return max(-q.x, -q.y); }
    let e_safe = max(e, 1e-4);
    let vn = v / e_safe;
    // Overflow-safe exact L^n norm `rn = ||v||_n / e`. Using radial Euclidean distance
    // `length(v) * (1 - 1/rn)` matches `max(-q.x, -q.y)` continuously along BOTH corner-quadrant
    // boundaries (`v.x = 0` and `v.y = 0`), preserves true unit-slope Euclidean exterior distance
    // (eliminating rectangular corner drop-shadow clipping artifacts), and smoothly blends to
    // `(rn - 1) * e` only deep inside the interior (`rn < 0.35`) to avoid any origin singularity.
    let vm = max(vn.x, vn.y);
    let u_n = vn / max(vm, 1e-6);
    let rn = vm * pow(pow(u_n.x, n) + pow(u_n.y, n), 1.0 / n);
    let d_norm = (rn - 1.0) * e_safe;
    if (rn <= 1e-4) { return d_norm; }
    let d_rad = length(v) * (1.0 - 1.0 / rn);
    return mix(d_norm, d_rad, smoothstep(0.0, 0.35, rn));
}

fn sd_figma_squircle(p: vec2<f32>, half: vec2<f32>, radii: vec4<f32>, sm: f32) -> f32 {
    var r = radii.x;
    if (p.x > 0.0) {
        r = select(radii.y, radii.z, p.y > 0.0);
    } else {
        r = select(radii.x, radii.w, p.y > 0.0);
    }
    let min_half = min(half.x, half.y);
    r = min(abs(r), min_half);
    let d_circ = sd_rounded(p, half, vec4<f32>(r));
    // Match Figma / Core Animation full-capsule behavior: when `r` reaches `min_half` (full
    // stadium pill such as Switch/Slider MagnifyLens), cornerSmoothing smoothly fades to 0 so
    // the horizontal straight rails stay parallel instead of egg-bulging.
    let cap_fade = clamp((min_half - r) / max(min_half * 0.25, 1.0), 0.0, 1.0);
    let sm_eff = sm * cap_fade;
    if (sm_eff <= 0.001 || r <= 1e-4) { return d_circ; }
    let d_cont = sd_continuous(p, half, r);
    if (sm_eff <= 0.601) {
        return mix(d_circ, d_cont, sm_eff / 0.6);
    }
    let t = clamp((sm_eff - 0.6) / 0.4, 0.0, 1.0);
    let k = mix(CONTINUOUS_K, 2.0, t);
    let e = min(k * r, min_half);
    let n = mix(4.0, 2.75, t);
    return mix(d_cont, sd_squircle_ln(p, half, e, n), t);
}

fn smin_quad(a: f32, b: f32, k: f32) -> f32 {
    let h = max(k - abs(a - b), 0.0) / max(k, 1e-4);
    return min(a, b) - h * h * k * 0.25;
}

fn sd_squircle(p: vec2<f32>, half: vec2<f32>, r_in: f32, p_exp: f32) -> f32 {
    let min_half = min(half.x, half.y);
    let r = min(abs(r_in), min_half);
    if (r <= 1e-4) {
        let q = abs(p) - half;
        return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
    }
    // Corner smoothing = 0.6 (p = 4.1): superellipse curvature reaches straight edges strictly at
    // `tangent_reach = 1.25 * r` (25pt for r = 20pt), preventing any Start/End arrow corner collision.
    let e = min(r * 1.25, min_half);
    return sd_squircle_ln(p, half, e, p_exp);
}

// Local coordinates q: q.x tangential along edge (0 at arrow center),
// q.y perpendicular outward (0 at body outer edge, +arrow_h at rounded tip, < 0 inside body).
fn sd_rounded_popover_arrow(q: vec2<f32>, arrow_w: f32, arrow_h: f32, tip_r: f32, s: f32) -> f32 {
    let w_half = arrow_w * 0.5;
    let r = min(tip_r, min(w_half, arrow_h) * 0.45);
    let h_c = max(arrow_h - r, 1.0);
    // Exact inverse core triangle half-width at q.y = 0 so inflating by r yields exact neck width
    // `arrow_w` and exact apex height `arrow_h` with a smooth circular arc of radius `tip_r`.
    let denom = max(h_c * h_c - r * r, 1e-3);
    let disc = max(h_c * h_c + w_half * w_half - r * r, 0.0);
    let w_c0 = max((w_half * h_c * h_c - h_c * r * sqrt(disc)) / denom, 1.0);

    let sink = 10.0 * s; // Sink 10pt deep into body to completely eliminate any horizontal throat seam.
    let tri_h = h_c + sink;
    let base_w = w_c0 * (tri_h / h_c);

    let t = vec2<f32>(abs(q.x), h_c - q.y);
    let dim = vec2<f32>(base_w, tri_h);
    let a = t - dim * clamp(dot(t, dim) / dot(dim, dim), 0.0, 1.0);
    let b = t - dim * vec2<f32>(clamp(t.x / dim.x, 0.0, 1.0), 1.0);
    let d2 = min(
        vec2<f32>(dot(a, a), -(t.x * dim.y - t.y * dim.x)),
        vec2<f32>(dot(b, b), -(t.y - dim.y)),
    );
    return -sqrt(d2.x) * sign(d2.y) - r;
}

// arrow_side: 0u=None, 1u=Top, 2u=Bottom, 3u=Left, 4u=Right
fn sd_popover_12way(
    p: vec2<f32>,
    half_size: vec2<f32>,
    corner_r: f32,
    squircle_p: f32,
    arrow_side: u32,
    arrow_offset: f32,
    arrow_w: f32,
    arrow_h: f32,
    tip_r: f32,
    neck_k: f32,
    s: f32,
) -> f32 {
    let d_body = sd_squircle(p, half_size, min(corner_r, min(half_size.x, half_size.y)), squircle_p);
    if (arrow_side == 0u) { return d_body; }

    var q = vec2<f32>(0.0);
    if (arrow_side == 1u) {        // Top
        q = vec2<f32>(p.x - arrow_offset, -(p.y + half_size.y));
    } else if (arrow_side == 2u) { // Bottom
        q = vec2<f32>(p.x - arrow_offset,  (p.y - half_size.y));
    } else if (arrow_side == 3u) { // Left (Leading)
        q = vec2<f32>(p.y - arrow_offset, -(p.x + half_size.x));
    } else {                       // Right (Trailing)
        q = vec2<f32>(p.y - arrow_offset,  (p.x - half_size.x));
    }

    let d_arrow = sd_rounded_popover_arrow(q, arrow_w, arrow_h, tip_r, s);
    return smin_quad(d_body, d_arrow, neck_k);
}

fn smooth_inner_ring(d: f32, sw: f32) -> f32 {
    return smoothstep(0.0, -0.70, d) * smoothstep(-sw - 0.70, -sw, d);
}

// Exact Euclidean SDF for an isosceles triangle with apex `(0, 0)`, base `y = q.y`, and
// base half-width `q.x` (negative inside, positive outside; `q.x == q.y` yields exact 45° flanks).
fn sd_isosceles_triangle(p_in: vec2<f32>, q: vec2<f32>) -> f32 {
    let t = vec2<f32>(abs(p_in.x), p_in.y);
    let dot_q = max(dot(q, q), 1e-6);
    let a = t - q * clamp(dot(t, q) / dot_q, 0.0, 1.0);
    let b = t - q * vec2<f32>(clamp(t.x / max(q.x, 1e-6), 0.0, 1.0), 1.0);
    let d2 = min(
        vec2<f32>(dot(a, a), -(t.x * q.y - t.y * q.x)),
        vec2<f32>(dot(b, b), -(t.y - q.y)),
    );
    return -sqrt(max(d2.x, 0.0)) * sign(d2.y);
}

// Single-pass analytic conjoined SDF (`sd_rounded` capsule/box + 45° rounded-tip pointer +
// smooth neck fillet) used for compact hover tooltips (`Weixin`).
fn sd_compact_tooltip(
    p: vec2<f32>,
    half_size: vec2<f32>,
    corner_r: f32,
    edge: u32,
    arrow_offset: f32,
    s: f32,
) -> f32 {
    let d_body = sd_rounded(p, half_size, vec4<f32>(min(corner_r, min(half_size.x, half_size.y))));
    var q = vec2<f32>(0.0);
    if (edge == 0u) {
        q = vec2<f32>(p.x - arrow_offset, -(p.y + half_size.y));
    } else if (edge == 1u) {
        q = vec2<f32>(p.x - arrow_offset, p.y - half_size.y);
    } else if (edge == 2u) {
        q = vec2<f32>(p.y - arrow_offset, -(p.x + half_size.x));
    } else {
        q = vec2<f32>(p.y - arrow_offset, p.x - half_size.x);
    }
    let arrow_h = 6.0 * s;
    let tip_r = 1.5 * s;
    let neck_k = 2.0 * s;
    let h_c = max(arrow_h - tip_r, 1.0);
    let sink = 4.0 * s;
    let tri_h = h_c + sink;
    let d_tri = sd_isosceles_triangle(vec2<f32>(q.x, h_c - q.y), vec2<f32>(tri_h, tri_h)) - tip_r;
    return smin_quad(d_body, d_tri, neck_k);
}

fn glass_sdf(p_screen: vec2<f32>) -> f32 {
    let half = u.rect_px.zw * 0.5;
    let center = u.rect_px.xy + half;
    let rel = p_screen - center;
    let flags = decode_flags(u.viewport_flags.w);

    var rel_eval = rel;
    var metric = 1.0;
    if ((flags & 512u) != 0u) {
        let sx = clamp(u.phys_meta.y, 0.55, 1.65);
        let sy = clamp(u.phys_meta.z, 0.55, 1.65);
        let sh = clamp(u.phys_meta.w, -0.30, 0.30);
        let det_s = sqrt(max(1.0 - sh * sh, 0.5));
        let pu = vec2<f32>(rel.x / sx, rel.y / sy);
        rel_eval = vec2<f32>(pu.x - sh * pu.y, -sh * pu.x + pu.y) / det_s;
        metric = min(sx, sy);
    }

    if ((flags & 16u) != 0u) {
        // Unified single-pass 12-way Popover / Compact Conjoined Tooltip SDF.
        let s = u.shape_params.y;
        let edge = u32(u.stroke_cartouche.z + 0.5);
        let corner_r = min(abs(u.radii_px.x), min(half.x, half.y));
        if ((flags & 2048u) != 0u) {
            let edge_half = select(half.x, half.y, edge >= 2u);
            let min_edge_inset = corner_r + 8.5 * s + 2.0 * s;
            let safe_inset = min(min_edge_inset, edge_half);
            let max_off = max(edge_half - safe_inset, 0.0);
            let arrow_off = clamp(u.stroke_cartouche.w * s, -max_off, max_off);
            return sd_compact_tooltip(rel_eval, half, corner_r, edge, arrow_off, s) * metric;
        }
        let arrow_side = edge + 1u; // 1u=Top, 2u=Bottom, 3u=Left, 4u=Right
        let arrow_w = 22.0 * s;
        let arrow_h = 11.0 * s;
        let tip_r = 2.5 * s;
        let neck_k = 5.0 * s;

        // Safe edge inset enforced directly against laid-out `half` so Start/End blend smoothly
        // into the `r = 20pt` continuous corner (`33pt` tip inset) without crowding toward center.
        let edge_half = select(half.x, half.y, edge >= 2u);
        let min_edge_inset = corner_r + arrow_w * 0.5 + 2.0 * s;
        let safe_inset = min(min_edge_inset, edge_half);
        let max_off = max(edge_half - safe_inset, 0.0);
        let raw_off = u.stroke_cartouche.w * s;
        var arrow_off = clamp(raw_off, -max_off, max_off);
        if ((flags & 64u) != 0u) {
            arrow_off = select(-max_off, max_off, raw_off >= 0.0);
        }
        let sq_p = select(4.1, max(u.phys_surf.w, 4.0), (flags & 512u) != 0u);
        return sd_popover_12way(rel_eval, half, corner_r, sq_p, arrow_side, arrow_off, arrow_w, arrow_h, tip_r, neck_k, s) * metric;
    }

    if ((flags & 512u) != 0u) {
        let min_half = min(half.x, half.y);
        let r = min(max(max(abs(u.radii_px.x), abs(u.radii_px.y)), max(abs(u.radii_px.z), abs(u.radii_px.w))), min_half);
        let cap_fade = clamp((min_half - r) / max(min_half * 0.20, 1.0), 0.0, 1.0);
        let n_eff = mix(2.0, max(u.phys_surf.w, 2.0), cap_fade);
        let e_reach = mix(r, min(r * 1.25, min_half), clamp((n_eff - 2.0) / 2.0, 0.0, 1.0));
        if (e_reach <= 1e-4) {
            let q = abs(rel_eval) - half;
            return (length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0)) * metric;
        }
        if (n_eff <= 2.02) {
            return sd_rounded(rel_eval, half, min(abs(u.radii_px), vec4<f32>(min_half))) * metric;
        }
        return sd_squircle_ln(rel_eval, half, e_reach, n_eff) * metric;
    }

    return sd_figma_squircle(rel_eval, half, u.radii_px, u.shape_params.x);
}

// ---------- Physical Optics (Snell-Descartes Surface Profiles, OKLCH Caustics & Analytical Shadows) ----------

const PI_F: f32 = 3.14159265359;
const N_DISP_R: f32 = 0.98;
const N_DISP_G: f32 = 1.00;
const N_DISP_B: f32 = 1.02;

// Kube.io Convex Squircle height profile: `y(x) = (1 - (1 - x)^4)^(1/4)` for normalized bezel depth `x in [0, 1]`.
fn surface_convex_squircle(x: f32) -> f32 {
    let omt = 1.0 - clamp(x, 0.0, 1.0);
    return pow(max(1.0 - pow(omt, 4.0), 0.0), 0.25);
}

// Kube.io Lip Bezel height profile: steep Convex Squircle outer meniscus over the outer ~55% of
// the bezel wall, transitioning via smootherstep into a gentle inner Concave surface-tension trough.
fn surface_lip_bezel(x: f32) -> f32 {
    let t = clamp(x, 0.0, 1.0);
    let conv = surface_convex_squircle(t);
    let lip_t = smoothstep(0.42, 1.0, t);
    let ss = lip_t * lip_t * lip_t * (lip_t * (lip_t * 6.0 - 15.0) + 10.0);
    return mix(conv, 1.0 - 0.18 * (1.0 - conv), ss) - 0.12 * sin(PI_F * lip_t);
}

// Exact Snell-Descartes ray deflection `tan(theta_i - theta_t)` along the curved glass bezel
// (combines `iyinchao/liquid-glass-studio` edgeFactor + `kube.io` Convex Squircle / Lip Bezel profiles).
fn snell_edge_factor(u_bevel: f32, ior: f32, lip_bezel: bool) -> f32 {
    if (u_bevel >= 0.999) { return 0.0; }
    let inv_ior = 1.0 / max(ior, 1.01);
    if (lip_bezel) {
        let eps = 0.018;
        let x0 = max(u_bevel - eps, 0.004);
        let x1 = min(u_bevel + eps, 0.996);
        let dydx = (surface_lip_bezel(x1) - surface_lip_bezel(x0)) / max(x1 - x0, 1e-4);
        let theta_i = atan(clamp(dydx * 1.45, -6.5, 6.5));
        let theta_t = asin(clamp(sin(theta_i) * inv_ior, -0.995, 0.995));
        // Physical optical thickness = base glassThickness + bezel height profile y(x) (`kube.io`),
        // so outer meniscus keeps full refractive bend instead of collapsing to zero at x = 0.
        let h_total = 0.85 + 0.45 * surface_lip_bezel(u_bevel);
        return tan(theta_i - theta_t) * h_total * (1.0 - smoothstep(0.84, 1.0, u_bevel));
    }
    let x_r = 1.0 - u_bevel;
    let theta_i = asin(clamp(x_r * x_r, 0.0, 0.992));
    let theta_t = asin(clamp(sin(theta_i) * inv_ior, -0.995, 0.995));
    return max(tan(theta_i - theta_t), 0.0);
}

fn bend_slope(t: f32, splay: f32) -> f32 {
    let u_val = clamp(1.0 - t, 0.0, 0.9999);
    let pw = mix(3.0, 2.2, clamp(splay, 0.0, 1.0));
    let slope = pow(u_val, pw - 1.0) * pow(max(1.0 - pow(u_val, pw), 1e-6), 1.0 / pw - 1.0);
    return atan(min(slope, 1e4));
}

fn fresnel_dielectric(cos_i: f32, ior: f32) -> f32 {
    let ci = clamp(cos_i, 0.0, 1.0);
    let r0 = (1.0 - ior) / (1.0 + ior);
    let f0 = r0 * r0;
    return f0 + (1.0 - f0) * pow(1.0 - ci, 5.0);
}

// Exact 5-Profile Analytic Height z(u) and Derivative dz/du + 3D Snell Law (shared with Optical Lab).
fn phys_smootherstep_deriv(u_in: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    let omt = 1.0 - t;
    let s = t * t * t * (10.0 - 15.0 * t + 6.0 * t * t);
    let ds = 30.0 * t * t * omt * omt;
    return vec2<f32>(s, ds);
}

fn phys_eval_convex_squircle(u_in: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    let w = 1.0 - t;
    let w2 = w * w;
    let m = max(1.0 - w2 * w2, 1e-4);
    let z = pow(m, 0.25);
    let dz = select((w2 * w) / pow(m, 0.75), 0.0, t >= 1.0);
    return vec2<f32>(z, dz);
}

fn phys_eval_surface_profile(mode: u32, u_in: f32, lip_mix: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    switch (mode) {
        case 0u: { // ConvexCircle
            let m = max(2.0 * t - t * t, 1e-4);
            let z = sqrt(m);
            let dz = select((1.0 - t) / z, 0.0, t >= 1.0);
            return vec2<f32>(z, dz);
        }
        case 1u: { // ConvexSquircle
            return phys_eval_convex_squircle(t);
        }
        case 2u: { // ConcaveBevel
            let m = max(1.0 - t * t, 1e-3);
            let rt = sqrt(m);
            let z = 1.0 - rt;
            let dz = (t / rt) * (1.0 - step(0.999, t));
            return vec2<f32>(z, dz);
        }
        case 3u: { // DivergingLens
            let sd = phys_smootherstep_deriv(t);
            return vec2<f32>(1.0 - 0.80 * sd.x, -0.80 * sd.y);
        }
        default: { // Lip (4u)
            let sq = phys_eval_convex_squircle(t);
            let sd = phys_smootherstep_deriv(t);
            let k = 0.12 * lip_mix;
            let g = 1.0 - k * sd.x;
            let dg = -k * sd.y;
            let dz_lip = max(sq.y * g + sq.x * dg, -0.04);
            return vec2<f32>(sq.x * g, dz_lip);
        }
    }
}

fn phys_eval_snell_shift(n_out: vec2<f32>, z: f32, dz_du: f32, bezel_px: f32, thick_px: f32, ch_ior: f32) -> vec2<f32> {
    let slope = (thick_px / max(bezel_px, 1.0)) * dz_du;
    let n_3d = normalize(vec3<f32>(n_out * slope, 1.0));
    let i_vec = vec3<f32>(0.0, 0.0, -1.0);
    let eta = 1.0 / max(ch_ior, 1.0);
    let r_vec = refract(i_vec, n_3d, eta);
    // Preserve finite base slab optical path near the outer rim (`z -> 0`) so overhanging lenses
    // (`MacSwitch` / `MacSlider`) pull underlying track colors cleanly out to ~1.5px of the bezel.
    let z_h = thick_px * (0.78 + 0.36 * z);
    return (r_vec.xy / max(-r_vec.z, 1e-4)) * z_h;
}

// Fast Abramowitz-Stegun erf (max error < 1.5e-7) for exact Gaussian inner/hollow shadow tails.
fn erf_fast(x: f32) -> f32 {
    let sgn = select(-1.0, 1.0, x >= 0.0);
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
    return sgn * y;
}

fn sample_backdrop_srgba(p_px: vec2<f32>, use_blur: bool) -> vec4<f32> {
    var raw: vec4<f32>;
    if (use_blur) {
        let uv = clamp((p_px - u.pyramid_place.xy) / max(u.pyramid_place.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        raw = textureSampleLevel(blurred, smp, uv, 0.0);
    } else {
        let uv = clamp(p_px / max(u.viewport_flags.xy, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        raw = textureSampleLevel(backdrop, smp, uv, 0.0);
    }
    let a = clamp(raw.a, 0.0, 1.0);
    let straight = select(vec3<f32>(0.0), clamp(raw.rgb / max(a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0)), a > 1e-5);
    let srgb = select(to_srgb3(straight), straight, u.viewport_flags.z > 0.5);
    return vec4<f32>(srgb, a);
}

fn eval_inner_shadow(p_screen: vec2<f32>, geom: vec4<f32>, rgba: vec4<f32>, base: vec4<f32>) -> vec4<f32> {
    if (rgba.a <= 0.0) { return base; }
    let s = u.shape_params.y;
    // Positive spread expands the exterior caster inward; negative spread retracts it outward.
    let d_shift = glass_sdf(p_screen - vec2<f32>(0.0, geom.x * s)) + geom.z * s;
    let sigma = max(geom.y * s * 0.5, 0.35);
    let mask = clamp(0.5 * (1.0 + erf_fast(d_shift / (1.41421356 * sigma))), 0.0, 1.0);
    return apply_blend_srgba(base, rgba.rgb, rgba.a * mask, u32(geom.w + 0.5));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + frame.projection.xy;
    let clip_a = clip_alpha_stops(p, in.clip, in.fade, frame.param0.zw);
    if (clip_a <= 0.0) { discard; }

    let s = u.shape_params.y;
    let flags = decode_flags(u.viewport_flags.w);
    let reduce_trans = (flags & 1u) != 0u;
    let high_contrast = (flags & 2u) != 0u;
    let has_blur = (flags & 4u) != 0u;
    let has_hollow_shadow = (flags & 8u) != 0u;
    let dark_mode = (flags & 32u) != 0u;
    let has_unified_drop_shadow = (flags & 256u) != 0u;

    let d = glass_sdf(p);
    let cov = smoothstep(0.70, -0.70, d) * u.shape_params.w;

    // Exterior SDF shadow strictly outside the unified contour (`*(1.0 - cov)` -> zero throat seam!):
    // - `has_hollow_shadow` (`MagnifyLens` Layer 1): hollow 1px-stroke Gaussian ring.
    // - `has_unified_drop_shadow` (`MacPopover` 12-way UNION): ambient + micro-contact Gaussian drop shadow
    //   evaluated directly on `d_popover`, wrapping cleanly around body + curved neck + 2.5pt rounded tip.
    var hollow_a = 0.0;
    if (has_unified_drop_shadow) {
        let ds = glass_sdf(p - vec2<f32>(0.0, u.light_shadow.z * s));
        let sig = max(u.light_shadow.w * s * 0.5, 1.0);
        let amb_a = select(0.18, 0.42, dark_mode);
        let amb = 0.5 * (1.0 - erf_fast(ds / (1.41421356 * sig))) * amb_a;
        let dc_s = glass_sdf(p - vec2<f32>(0.0, 1.5 * s));
        let contact_a = select(0.08, 0.18, dark_mode);
        let contact = 0.5 * (1.0 - erf_fast(dc_s / (1.41421356 * (2.5 * s)))) * contact_a;
        hollow_a = clamp((amb + contact * (1.0 - amb)) * u.shape_params.w, 0.0, 1.0) * (1.0 - cov);
    } else if (has_hollow_shadow && !reduce_trans) {
        let ds = glass_sdf(p - vec2<f32>(0.0, u.light_shadow.z * s));
        let sig = max(u.light_shadow.w * s * 0.5, 0.5);
        let c_out = 0.5 * (1.0 + erf_fast((ds + 1.0 * s) / (1.41421356 * sig)));
        let c_in = 0.5 * (1.0 + erf_fast(ds / (1.41421356 * sig)));
        hollow_a = clamp((c_out - c_in) * 0.50 * u.shape_params.w, 0.0, 1.0) * (1.0 - cov);
    }

    if (cov <= 0.0) {
        if (hollow_a > 0.0) {
            return vec4<f32>(0.0, 0.0, 0.0, hollow_a * clip_a);
        }
        discard;
    }

    // Reduce Transparency fast path: high-contrast opaque matte fill (>= 0.96), zero refraction/blur.
    if (reduce_trans) {
        let default_matte = select(vec3<f32>(0.96, 0.96, 0.97), vec3<f32>(0.16, 0.16, 0.18), dark_mode);
        var matte = select(default_matte, u.base_fill0_rgba.rgb, u.base_fill0_rgba.a >= 0.95);
        let matte_a = max(u.base_fill0_rgba.a, 0.96);
        if (u.stroke_cartouche.y > 0.0) {
            let sw = max(u.stroke_cartouche.x, select(1.0, 1.5, high_contrast)) * s;
            let ring = smooth_inner_ring(d, sw);
            let matte_luma = dot(matte, vec3<f32>(0.2126, 0.7152, 0.0722));
            let light_surface = matte_luma > 0.65;
            let rim_col = select(vec3<f32>(1.0), vec3<f32>(0.0), light_surface);
            let rim_a = select(select(0.28, 0.18, light_surface), select(0.72, 0.55, light_surface), high_contrast)
                * clamp(u.stroke_cartouche.y, 0.0, 1.0);
            matte = mix(matte, rim_col, rim_a * ring);
        }
        let out_rgb = select(to_lin3(matte), matte, u.viewport_flags.z > 0.5);
        let a = matte_a * cov;
        return vec4<f32>(out_rgb * a * clip_a, (a + hollow_a) * clip_a);
    }

    // SDF gradient -> outward unit normal (points from glass interior toward outer wall).
    let e = 0.5;
    let gx = glass_sdf(p + vec2<f32>(e, 0.0)) - glass_sdf(p - vec2<f32>(e, 0.0));
    let gy = glass_sdf(p + vec2<f32>(0.0, e)) - glass_sdf(p - vec2<f32>(0.0, e));
    let g_len = length(vec2<f32>(gx, gy));
    let n_out = select(vec2<f32>(0.0, 0.0), vec2<f32>(gx, gy) / g_len, g_len > 1e-5);

    // Unified 3D Snell-Descartes Optical Path (`flags & 512u`, bit-exact with Optical Lab).
    if ((flags & 512u) != 0u) {
        let half_min = min(u.rect_px.z, u.rect_px.w) * 0.5;
        let raw_bezel = max(u.phys_geom.x * s, 2.0);
        let eff_bezel = min(raw_bezel, max(half_min * 0.92, 2.0));
        let geom_ratio = eff_bezel / raw_bezel;
        let eff_thick = max(u.phys_geom.y * s * geom_ratio, 0.0);
        let u_bezel = clamp(max(-d, 0.0) / eff_bezel, 0.0, 1.0);

        let prof_mode = u32(u.phys_meta.x + 0.5);
        let prof = phys_eval_surface_profile(prof_mode, u_bezel, u.phys_surf.x);
        let z = prof.x;
        let dz_du = prof.y;

        let disp = max(u.phys_geom.w, 0.0);
        let ior_g = max(u.phys_geom.z, 1.0);
        let ior_r = select(max(ior_g - disp, 1.001), ior_g, disp <= 1e-6);
        let ior_b = ior_g + disp;

        let pres = u.shape_params.w;
        let shift_r = phys_eval_snell_shift(n_out, z, dz_du, eff_bezel, eff_thick, ior_r) * pres;
        let shift_g = phys_eval_snell_shift(n_out, z, dz_du, eff_bezel, eff_thick, ior_g) * pres;
        let shift_b = phys_eval_snell_shift(n_out, z, dz_du, eff_bezel, eff_thick, ior_b) * pres;

        let sharp_r = sample_backdrop_srgba(p + shift_r, false);
        let sharp_g = sample_backdrop_srgba(p + shift_g, false);
        let sharp_b = sample_backdrop_srgba(p + shift_b, false);
        var glass = vec4<f32>(sharp_r.r, sharp_g.g, sharp_b.b, sharp_g.a);

        let frost_mix = clamp(u.phys_surf.y, 0.0, 1.0);
        if (has_blur && u.shape_params.z > 0.0 && frost_mix > 1e-4) {
            let blur_r = sample_backdrop_srgba(p + shift_r, true);
            let blur_g = sample_backdrop_srgba(p + shift_g, true);
            let blur_b = sample_backdrop_srgba(p + shift_b, true);
            let blur_col = vec4<f32>(blur_r.r, blur_g.g, blur_b.b, blur_g.a);
            glass = mix(glass, blur_col, frost_mix * pres);
        }
        let refracted_rgb = glass.rgb;

        // Colorless body tint via Porter-Duff so both opaque scenes (`a=1` -> exact mix) and
        // transparent DComp surfaces (`a=0`) preserve clean optics without false grey mud.
        let tint_col = select(vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(0.96, 0.98, 1.0), dark_mode);
        glass = apply_blend_srgba(glass, tint_col, clamp(u.phys_surf.z * pres, 0.0, 1.0), 0u);

        // Optional explicit fill layers (e.g. `SmallTinted` White Backing + Blue LINEAR_BURN).
        glass = apply_blend_srgba(glass, u.base_fill0_rgba.rgb, u.base_fill0_rgba.a, u.blend_modes.x);
        glass = apply_blend_srgba(glass, u.base_fill1_rgba.rgb, u.base_fill1_rgba.a, u.blend_modes.y);
        glass = apply_blend_srgba(glass, u.base_fill2_rgba.rgb, u.base_fill2_rgba.a, u.blend_modes.z);

        // Ambient-saturated directional clear-coat specular + opposite rim + 0.5pt contour.
        let spec_op = u.phys_spec.x * pres;
        if (spec_op > 1e-4) {
            let luma = dot(refracted_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            let sat_rgb = max(
                vec3<f32>(luma) + (refracted_rgb - vec3<f32>(luma)) * u.phys_spec.z,
                vec3<f32>(0.0),
            );
            let spec_col = mix(vec3<f32>(1.0), clamp(sat_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 0.42);

            let l_dir = vec2<f32>(cos(u.light_shadow.x), sin(u.light_shadow.x));
            let spec_falloff = u.phys_spec.y;
            let opp_gain = u.phys_spec.w;
            let primary_lobe = pow(max(dot(n_out, l_dir), 0.0), spec_falloff);
            let opposite_lobe = opp_gain * pow(max(dot(n_out, -l_dir), 0.0), spec_falloff + 1.0);
            let rim_band = exp(-pow(u_bezel / 0.24, 2.0));
            let spec_w = (primary_lobe + opposite_lobe) * rim_band * spec_op;

            let stroke_w = 0.5 * s;
            let inner_rim = smooth_inner_ring(d, stroke_w)
                * (0.14 + 0.48 * (primary_lobe + opposite_lobe))
                * spec_op;

            let spec_m = clamp(spec_w + inner_rim, 0.0, 1.0);
            let spec_add = spec_col * spec_m;
            if (spec_m > 1e-4) {
                let a_b = glass.a;
                let a_o = clamp(a_b + spec_m * (1.0 - a_b), 0.0, 1.0);
                if (a_o > 1e-5) {
                    let pm_spec = min(glass.rgb * a_b + spec_add, vec3<f32>(a_o));
                    glass = vec4<f32>(pm_spec / a_o, a_o);
                }
            }

            // Crisp 0.5pt edge definition over bright white light-mode paper without touching center pixels.
            if (!dark_mode) {
                let edge_mask = smooth_inner_ring(d, stroke_w);
                let dark_edge = edge_mask * 0.11 * spec_op;
                if (dark_edge > 1e-4) {
                    glass = vec4<f32>(max(glass.rgb - vec3<f32>(dark_edge), vec3<f32>(0.0)), glass.a);
                }
            }
        }

        // Optional explicit stroke (used by high contrast or calibrated component bezels).
        let sw_p = u.stroke_cartouche.x * s;
        if (sw_p > 0.0 && u.stroke_cartouche.y > 0.0) {
            let ring = smooth_inner_ring(d, sw_p);
            let stroke_col = select(vec3<f32>(0.80), vec3<f32>(0.65), dark_mode);
            glass = apply_blend_srgba(glass, stroke_col, u.stroke_cartouche.y * ring, u.blend_modes.w);
        }

        let out_rgb_p = select(to_lin3(glass.rgb), glass.rgb, u.viewport_flags.z > 0.5);
        let glass_a_p = glass.a * cov;
        return vec4<f32>(out_rgb_p * glass_a_p * clip_a, (glass_a_p + hollow_a) * clip_a);
    }

    // Two-Pass Physical Liquid Glass Optical Refraction (`SKILL.md` §3):
    // - Pass 1 rendered underlying tracks, ticks, switches, and wallpaper into `backdrop`
    //   (`scene_backdrop_tex`) and its downsampled pyramid `blurred` (`blurred_backdrop_tex`).
    // - Pass 2 evaluates either Convex Squircle (`lip_bezel == false`: Sliders, Popovers, Panels,
    //   Dock) or Lip Bezel (`lip_bezel == true`: Switch MagnifyLens surface-tension ring) and
    //   samples `p - n_out * shift` (pulling interior pixels outward toward curved glass walls)
    //   with Cauchy RGB chromatic dispersion.
    let refr = u.optics.x;
    let depth_pt = u.optics.y;
    let disp = u.optics.z;
    let splay = u.optics.w;
    let lip_bezel = (flags & 128u) != 0u;
    let half_min = min(u.rect_px.z, u.rect_px.w) * 0.5;
    let h_in = max(-d, 0.0);

    let is_clear_lens = (u.shape_params.z <= 0.001) && (refr > 0.01);
    let is_popover_cartouche = (flags & 16u) != 0u;
    var bevel_px = clamp(depth_pt * (0.45 + 0.20 * splay) * s, 9.0 * s, max(half_min * 0.64, 2.0));
    var max_shift_px = clamp(depth_pt * 0.48, 8.0, 17.0) * refr * s;
    if (is_clear_lens) {
        if (lip_bezel) {
            // Switch MagnifyLens (`Lip Bezel`): ~5.6pt optical meniscus wall with ~5.0pt Snell bend
            // so exterior overhang stays crystal-clear transparent while vertical color seams & track
            // boundaries visibly refract >= 1.5px across the curved lip wall.
            bevel_px = clamp(depth_pt * 1.40 * s, 3.8 * s, max(half_min * 0.44, 2.0));
            max_shift_px = clamp(depth_pt * 1.40 * s, 3.8 * s, 5.4 * s) * refr;
        } else {
            // Slider MagnifyLens (`Convex Squircle`): curved meniscus wall (~5.5pt) that flares the
            // blue track into a fisheye trumpet at left/right walls and stretches ticks passing under
            // the bottom bevel vertically into water drops while preserving clear upper/lower glass.
            bevel_px = clamp(depth_pt * 1.45 * s, 4.0 * s, max(half_min * 0.56, 2.0));
            max_shift_px = clamp(depth_pt * 1.35 * s, 3.8 * s, 5.6 * s) * refr;
        }
    } else if (is_popover_cartouche) {
        // Unified 12-way Popover cartouche: keep bevel refraction silky around `r = 20pt` walls and
        // `smin_quad` neck without over-folding opposite flanks inside the 11pt-tall arrow beak.
        bevel_px = clamp(depth_pt * 0.34 * s, 7.0 * s, max(half_min * 0.50, 2.0));
        max_shift_px = clamp(depth_pt * 0.24, 4.5, 7.2) * refr * s;
    }
    let u_bevel = clamp(h_in / max(bevel_px, 1.0), 0.0, 1.0);
    let ior = 1.0 + 0.58 * refr;

    // Physical Snell-Descartes ray deflection (`tan(theta_i - theta_t)`) across the curved meniscus
    // wall (0.0 in flat interior -> zero flat-center distortion, smooth liquid bending along bezel).
    let raw_edge = snell_edge_factor(u_bevel, ior, lip_bezel);
    let edge_gain = select(select(1.18, 1.35, is_clear_lens), 1.55, lip_bezel);
    let shift = clamp(raw_edge * edge_gain, -0.45, 1.15) * max_shift_px * u.shape_params.w;

    // Chromatic RGB dispersion using physical per-channel IOR offsets (N_R=0.98, N_G=1.0, N_B=1.02)
    // along high-slope curved glass walls (zero shift at flat center -> pure neutral center).
    let eff_disp = select(disp, max(disp, 0.14), is_clear_lens && (disp <= 0.001) && (u.stroke_cartouche.y > 0.0 || has_hollow_shadow));
    let disp_gain = 14.0 * eff_disp;

    let p_r = p - n_out * (shift * (1.0 - (N_DISP_R - 1.0) * disp_gain));
    let p_g = p - n_out * (shift * (1.0 - (N_DISP_G - 1.0) * disp_gain));
    let p_b = p - n_out * (shift * (1.0 - (N_DISP_B - 1.0) * disp_gain));

    let use_blur = has_blur && (u.shape_params.z > 0.0);
    var glass: vec4<f32>;
    if (use_blur) {
        // Dual-texture physical glass composition (`iyinchao/liquid-glass-studio` getTextureDispersion):
        // curved outer meniscus stays optically crisper (`blur_mix -> 0.18`), smoothly transitioning
        // into deep frosted interior blur (`blur_mix -> 1.0`) as glass thickness levels off.
        let sharp_r = sample_backdrop_srgba(p_r, false);
        let sharp_g = sample_backdrop_srgba(p_g, false);
        let sharp_b = sample_backdrop_srgba(p_b, false);
        let blur_r = sample_backdrop_srgba(p_r, true);
        let blur_g = sample_backdrop_srgba(p_g, true);
        let blur_b = sample_backdrop_srgba(p_b, true);
        let sharp_col = vec4<f32>(sharp_r.r, sharp_g.g, sharp_b.b, sharp_g.a);
        let blur_col = vec4<f32>(blur_r.r, blur_g.g, blur_b.b, blur_g.a);
        let blur_mix = mix(1.0 - 0.68 * clamp(refr, 0.0, 1.0), 1.0, smoothstep(0.0, 0.45, u_bevel));
        glass = mix(sharp_col, blur_col, blur_mix);
    } else {
        let bd_r = sample_backdrop_srgba(p_r, false);
        let bd_g = sample_backdrop_srgba(p_g, false);
        let bd_b = sample_backdrop_srgba(p_b, false);
        glass = vec4<f32>(bd_r.r, bd_g.g, bd_b.b, bd_g.a);
    }
    let refracted_rgb = glass.rgb;

    // Multi-layer Figma Fill + Shadow blend stack (exact W3C Porter-Duff over opaque & transparent DComp surfaces).
    glass = apply_blend_srgba(glass, u.base_fill0_rgba.rgb, u.base_fill0_rgba.a, u.blend_modes.x);
    glass = apply_blend_srgba(glass, u.base_fill1_rgba.rgb, u.base_fill1_rgba.a, u.blend_modes.y);
    glass = apply_blend_srgba(glass, u.base_fill2_rgba.rgb, u.base_fill2_rgba.a, u.blend_modes.z);

    // Dual-sided analytical INNER_SHADOW clear-coat rims.
    glass = eval_inner_shadow(p, u.inner0_geom, u.inner0_rgba, glass);
    glass = eval_inner_shadow(p, u.inner1_geom, u.inner1_rgba, glass);

    // Perceptual OKLCH Fresnel + Dual-Lobe Directional Glare Caustics (`iyinchao/liquid-glass-studio`):
    // Derives luminous curved glass highlights directly from the refracted backdrop's OKLCH hue &
    // chroma rather than flat chalk-white strokes, with natural grazing-angle Fresnel rim glow.
    let tilt = bend_slope(u_bevel, splay);
    let fres = fresnel_dielectric(cos(tilt), ior);
    let lint = u.light_shadow.y;
    if (lint > 0.0) {
        let fres_range = max(bevel_px * 0.92, 6.0 * s);
        let fres_geo = pow(clamp(1.0 - h_in / fres_range, 0.0, 1.0), 4.5);
        let fres_w = clamp(fres_geo * (0.28 + 0.55 * fres) * lint * 1.45 * u.shape_params.w, 0.0, 0.65);
        if (fres_w > 1e-4) {
            let fres_col = oklch_boost_srgb(glass.rgb, select(0.16, 0.24, dark_mode), 0.12);
            glass = vec4<f32>(mix(glass.rgb, fres_col, fres_w), clamp(glass.a + fres_w * 0.35 * (1.0 - glass.a), 0.0, 1.0));
        }

        // Dual-lobe opposing directional glare (`sin(2 * (normal_angle - pi/4 + light_angle))`)
        // boosting both OKLCH lightness and chroma of the refracted background for authentic glass caustics,
        // modulated along curved outer bevels by prismatic chromatic dispersion (`gpui-liquid-glass` style).
        let ang = u.light_shadow.x;
        let n_ang = atan2(n_out.y, n_out.x);
        let glare_phase = (n_ang - PI_F * 0.25 + ang) * 2.0;
        let diag = sin(glare_phase);
        let bevel_prism = select(
            0.0,
            exp(-pow(h_in / max(bevel_px * 0.28, 2.2 * s), 2.0))
                * clamp(disp * 2.2, 0.0, 0.6)
                * clamp(refr, 0.0, 1.2)
                * lint
                * u.shape_params.w,
            disp > 0.001 && refr > 0.001,
        );
        let prism_shift = mix(
            vec3<f32>(1.0),
            vec3<f32>(1.0 + 0.14 * diag, 1.0, 1.0 - 0.14 * diag),
            clamp(bevel_prism * 2.0, 0.0, 1.0),
        );
        let primary_side = select(0.58, 1.0, dot(n_out, vec2<f32>(-sin(ang), -cos(ang))) >= -0.15);
        let glare_ang_w = pow(clamp(0.5 + 0.5 * diag, 0.0, 1.0), 1.6) * primary_side;
        let glare_range = max(bevel_px * 0.52, 3.6 * s);
        let glare_geo = pow(clamp(1.0 - h_in / glare_range, 0.0, 1.0), 3.6);
        let caustic_w = clamp(glare_ang_w * glare_geo * lint * 2.1 * u.shape_params.w, 0.0, 0.78);
        if (caustic_w > 1e-4) {
            let caustic_base = oklch_boost_srgb(mix(refracted_rgb, glass.rgb, 0.35), select(0.32, 0.42, dark_mode), 0.30);
            let caustic_col = clamp(caustic_base * prism_shift, vec3<f32>(0.0), vec3<f32>(1.0));
            let a_b = glass.a;
            let a_o = clamp(a_b + caustic_w * 0.45 * (1.0 - a_b), 0.0, 1.0);
            glass = vec4<f32>(mix(glass.rgb, caustic_col, caustic_w), a_o);
        }

        // Whisper-thin grazing Fresnel wall catchlight (outer 1.5pt) + directional specular accent.
        let l_dir = vec2<f32>(-sin(ang), -cos(ang));
        let face_hi = max(dot(n_out, l_dir), 0.0);
        let face_lo = max(-dot(n_out, l_dir), 0.0);
        let line = exp(-pow((h_in - 0.85 * s) / max(0.58 * s, 0.25), 2.0) * 0.5);
        let spec = clamp(
            lint * line * (0.62 * pow(face_hi, 2.0) + 0.28 * pow(face_lo, 2.4)) * u.shape_params.w,
            0.0,
            0.75,
        );
        let wall_fres = smooth_inner_ring(d, 1.5 * s)
            * fres
            * lint
            * select(0.24, 0.34, dark_mode)
            * (0.35 + 0.65 * pow(clamp(0.5 + 0.5 * diag, 0.0, 1.0), 1.4))
            * u.shape_params.w;
        let rim_energy = clamp(spec + wall_fres, 0.0, 0.85);
        if (rim_energy > 1e-4) {
            let a_b = glass.a;
            let a_o = clamp(a_b + rim_energy * (1.0 - a_b), 0.0, 1.0);
            if (a_o > 1e-5) {
                let rim_tint = clamp(prism_shift, vec3<f32>(0.85), vec3<f32>(1.15));
                let pm_spec = min(glass.rgb * a_b + rim_tint * rim_energy, vec3<f32>(a_o));
                glass = vec4<f32>(pm_spec / a_o, a_o);
            }
        }
    } else if (is_clear_lens && (has_hollow_shadow || u.stroke_cartouche.y > 0.0)) {
        // Crystal-clear MagnifyLens optical droplet: OKLCH-boosted curved meniscus glare +
        // delicate grazing specular arcs strictly confined to the outer curved wall.
        let rim_arc = exp(-pow((h_in - 0.85 * s) / max(0.65 * s, 0.28), 2.0));
        let top_arc = pow(max(-n_out.y, 0.0), 1.6);
        let bot_arc = pow(max(n_out.y, 0.0), 1.8);
        let side_arc = abs(n_out.x);
        let dark_scale = select(1.0, 0.72, dark_mode);
        let lens_caustic = pow(1.0 - u_bevel, 3.2) * (0.28 * top_arc + 0.20 * bot_arc + 0.14 * fres) * dark_scale * u.shape_params.w;
        if (lens_caustic > 1e-4) {
            let c_col = oklch_boost_srgb(refracted_rgb, 0.26, 0.24);
            glass = vec4<f32>(mix(glass.rgb, c_col, clamp(lens_caustic, 0.0, 0.55)), glass.a);
        }
        let spec_band = clamp(
            rim_arc * (0.38 * top_arc + 0.26 * bot_arc + 0.12 * side_arc) * dark_scale * u.shape_params.w,
            0.0,
            0.55,
        );
        let meniscus_ring = exp(-pow((h_in - 1.85 * s) / max(1.00 * s, 0.35), 2.0)) * (0.048 + 0.040 * side_arc) * u.shape_params.w;
        if (meniscus_ring > 1e-4) {
            glass = apply_blend_srgba(glass, vec3<f32>(0.0), meniscus_ring, 0u);
        }
        if (spec_band > 1e-4) {
            let a_b = glass.a;
            let a_o = clamp(a_b + spec_band * (1.0 - a_b), 0.0, 1.0);
            if (a_o > 1e-5) {
                let pm_spec = min(glass.rgb * a_b + vec3<f32>(spec_band), vec3<f32>(a_o));
                glass = vec4<f32>(pm_spec / a_o, a_o);
            }
        }
    }

    // Optional inside hairline contour stroke:
    // - `flags & 1024u`: single-pass top-lit specular clear-coat capsule rim (zero 2x2 fwidth stepping).
    // - `flags & 2048u`: unified conjoined tooltip hairline sharing the exact union SDF `d`.
    // - default: legacy 0.5px `#CCCCCC` contour (`MagnifyLens`).
    let sw = u.stroke_cartouche.x * s;
    if (sw > 0.0 && u.stroke_cartouche.y > 0.0) {
        let ring = smooth_inner_ring(d, sw);
        if ((flags & 1024u) != 0u) {
            let half_h = max(u.rect_px.w * 0.5, 1.0);
            let rel_y = p.y - (u.rect_px.y + half_h);
            let t_y = clamp((rel_y + half_h) / (2.0 * half_h), 0.0, 1.0);
            let spec_fall = mix(1.0, select(0.38, 0.32, dark_mode), t_y);
            let rim_col = select(vec3<f32>(0.96, 0.97, 1.0), vec3<f32>(1.0), dark_mode);
            glass = apply_blend_srgba(
                glass,
                rim_col,
                clamp(u.stroke_cartouche.y * spec_fall * ring, 0.0, 1.0),
                u.blend_modes.w,
            );
        } else if ((flags & 2048u) != 0u) {
            let rim_col = select(vec3<f32>(0.0), vec3<f32>(1.0), dark_mode);
            glass = apply_blend_srgba(glass, rim_col, clamp(u.stroke_cartouche.y * ring, 0.0, 1.0), u.blend_modes.w);
        } else {
            let stroke_col = select(vec3<f32>(0.80), vec3<f32>(0.65), dark_mode);
            glass = apply_blend_srgba(glass, stroke_col, u.stroke_cartouche.y * ring, u.blend_modes.w);
        }
    }

    let out_rgb = select(to_lin3(glass.rgb), glass.rgb, u.viewport_flags.z > 0.5);
    let glass_a = glass.a * cov;
    return vec4<f32>(out_rgb * glass_a * clip_a, (glass_a + hollow_a) * clip_a);
}
