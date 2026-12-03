// Independent 2-Pass Optical & Physics Lab WGSL Shaders (`crates/shell-ui`).
// Zero modifications to vendored `vendor/rune`.

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> VOut {
    // Oversized single fullscreen triangle covering NDC [-1, 1] x [-1, 1] with UV [0, 1]^2.
    let x = select(-1.0, 3.0, vi == 1u);
    let y = select(-1.0, 3.0, vi == 2u);
    var o: VOut;
    o.pos = vec4<f32>(x, y, 0.0, 1.0);
    o.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return o;
}

// ---------------------------------------------------------------------------
// Pass 1A & 1B: Bit-Exact Scene Blit + Multi-Level Dual-Kawase + Separable Gaussian Blur
// ---------------------------------------------------------------------------

struct BlurUniforms {
    texel_step: vec2<f32>, // (1/w, 0) / (0, 1/h) for separable blur; (1/src_w, 1/src_h) for Kawase
    sigma_px: f32,
    _pad: f32,
};

@group(0) @binding(0) var blur_src_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_smp: sampler;
@group(0) @binding(2) var<uniform> blur_u: BlurUniforms;

// Pass 1A bit-exact copy into `scene_backdrop_tex` (cleared via `LoadOp::Clear(window_bg)`).
@fragment
fn fs_blit(in: VOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(blur_src_tex));
    let coord = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), max(dims - vec2<i32>(1), vec2<i32>(0)));
    return textureLoad(blur_src_tex, coord, 0);
}

// Pass 1B Multi-Level Dual-Kawase 5-tap downsample (covers 4x4 source block smoothly).
@fragment
fn fs_kawase_down(in: VOut) -> @location(0) vec4<f32> {
    let hp = blur_u.texel_step;
    let z = vec2<f32>(0.0);
    let o = vec2<f32>(1.0);
    var acc = textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv, z, o), 0.0) * 4.0;
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(-hp.x, -hp.y), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>( hp.x, -hp.y), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(-hp.x,  hp.y), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>( hp.x,  hp.y), z, o), 0.0);
    return acc * 0.125;
}

// Pass 1B Multi-Level Dual-Kawase 8-tap tent upsample (smooth anti-aliased reconstruction).
@fragment
fn fs_kawase_up(in: VOut) -> @location(0) vec4<f32> {
    let hp = blur_u.texel_step * 0.5;
    let z = vec2<f32>(0.0);
    let o = vec2<f32>(1.0);
    var acc = textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(-hp.x * 2.0, 0.0), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>( hp.x * 2.0, 0.0), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(0.0, -hp.y * 2.0), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(0.0,  hp.y * 2.0), z, o), 0.0);
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(-hp.x,  hp.y), z, o), 0.0) * 2.0;
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>( hp.x,  hp.y), z, o), 0.0) * 2.0;
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>(-hp.x, -hp.y), z, o), 0.0) * 2.0;
    acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + vec2<f32>( hp.x, -hp.y), z, o), 0.0) * 2.0;
    return acc / 12.0;
}

// Pass 1B Separable Gaussian H/V pass at active pyramid level (up to ±24 taps >= 3.0 sigma).
@fragment
fn fs_blur(in: VOut) -> @location(0) vec4<f32> {
    let sigma = max(blur_u.sigma_px, 0.25);
    let taps = clamp(i32(ceil(sigma * 3.0)), 1, 24);
    let inv_two_s2 = 0.5 / (sigma * sigma);
    var acc = textureSampleLevel(blur_src_tex, blur_smp, in.uv, 0.0);
    var w_sum = 1.0;
    for (var i = 1; i <= 24; i = i + 1) {
        if (i > taps) { break; }
        let fi = f32(i);
        let w = exp(-fi * fi * inv_two_s2);
        let off = blur_u.texel_step * fi;
        acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv + off, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0) * w;
        acc += textureSampleLevel(blur_src_tex, blur_smp, clamp(in.uv - off, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0) * w;
        w_sum += 2.0 * w;
    }
    return acc / w_sum;
}

// ---------------------------------------------------------------------------
// Pass 2: Physical 3D Snell Liquid Glass Composite + 5 Shader Debug Channels
// ---------------------------------------------------------------------------

// Exact 96-byte 16-byte-aligned uniform layout matching Rust `LiquidGlassUniforms`.
struct LiquidGlassUniforms {
    // Offset 0..16
    rect_center: vec2<f32>,
    half_size: vec2<f32>,
    // Offset 16..32
    viewport_size: vec2<f32>,
    corner_radius: f32,
    squircle_n: f32,
    // Offset 32..48
    bezel_width_px: f32,
    glass_thickness_px: f32,
    ior: f32,
    dispersion: f32,
    // Offset 48..64
    lip_mix: f32,
    frost_mix: f32,
    tint_alpha: f32,
    light_angle_rad: f32,
    // Offset 64..80
    specular_opacity: f32,
    specular_falloff: f32,
    specular_saturation: f32,
    opposite_rim_gain: f32,
    // Offset 80..96
    profile_mode: u32,
    debug_view: u32,
    arrow_packed_side: u32,
    arrow_offset_px: f32,
};

struct StageAuxUniforms {
    // dark_mode, reduce_transparency, active_presence, dpi_scale
    flags: vec4<f32>,
    // resting solid knob rect in px: (center_x, center_y, half_w, half_h); half_w <= 0 disables rest knob
    rest_knob: vec4<f32>,
    // (sx, sy, shear, glare_tilt_rad)
    jelly_deform: vec4<f32>,
    // (orb_cx_px, orb_cy_px, orb_r_px, merge_k_px); w <= 0.5 disables merge orb
    merge_orb: vec4<f32>,
    // (tint_r, tint_g, tint_b, use_custom_tint): custom smoked/frosted body tint when w > 0.5
    tint_rgba: vec4<f32>,
    // (vibrancy_saturation, outer_dark_ring_alpha, sheen_alpha, sheen_luma)
    vibrancy_and_bezel: vec4<f32>,
};

@group(0) @binding(0) var sharp_tex: texture_2d<f32>;
@group(0) @binding(1) var blur_tex: texture_2d<f32>;
@group(0) @binding(2) var linear_smp: sampler;
@group(0) @binding(3) var<uniform> u: LiquidGlassUniforms;
@group(0) @binding(4) var<uniform> aux: StageAuxUniforms;

// ---------- Superellipse & Unified 12-Way Popover SDF ----------

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sd_superellipse_ln(p: vec2<f32>, half: vec2<f32>, e_in: f32, n: f32) -> f32 {
    let min_half = min(half.x, half.y);
    let e = min(max(e_in, 0.0), min_half);
    if (e <= 1e-4) {
        let q = abs(p) - half;
        return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0);
    }
    if (n <= 2.02) {
        return sd_rounded_box(p, half, e);
    }
    let q = half - abs(p);
    let v = vec2<f32>(e) - q;
    if (v.x <= 0.0 || v.y <= 0.0) {
        return max(-q.x, -q.y);
    }
    let vn = v / e;
    let vm = max(vn.x, vn.y);
    let u_n = vn / max(vm, 1e-6);
    let rn = vm * pow(pow(u_n.x, n) + pow(u_n.y, n), 1.0 / n);
    let d_norm = (rn - 1.0) * e;
    if (rn <= 1e-4) {
        return d_norm;
    }
    let d_rad = length(v) * (1.0 - 1.0 / rn);
    return mix(d_norm, d_rad, smoothstep(0.0, 0.35, rn));
}

fn smin_quad(a: f32, b: f32, k: f32) -> f32 {
    let h = max(k - abs(a - b), 0.0) / max(k, 1e-4);
    return min(a, b) - h * h * k * 0.25;
}

fn sd_rounded_popover_arrow(q: vec2<f32>, arrow_w: f32, arrow_h: f32, tip_r: f32, s: f32) -> f32 {
    let w_half = arrow_w * 0.5;
    let r = min(tip_r, min(w_half, arrow_h) * 0.45);
    let h_c = max(arrow_h - r, 1.0);
    let denom = max(h_c * h_c - r * r, 1e-3);
    let disc = max(h_c * h_c + w_half * w_half - r * r, 0.0);
    let w_c0 = max((w_half * h_c * h_c - h_c * r * sqrt(disc)) / denom, 1.0);

    let sink = 10.0 * s;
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

fn eval_shape_sdf(p_px: vec2<f32>) -> f32 {
    let rel = p_px - u.rect_center;
    let min_half = min(u.half_size.x, u.half_size.y);
    let r = min(abs(u.corner_radius), min_half);
    let s = max(aux.flags.w, 1.0);

    if (u.arrow_packed_side != 0u) {
        let e = min(r * 1.25, min_half);
        let d_body = sd_superellipse_ln(rel, u.half_size, e, max(u.squircle_n, 4.0));
        let arrow_w = 22.0 * s;
        let arrow_h = 11.0 * s;
        let tip_r = 2.5 * s;
        let neck_k = 5.0 * s;

        var q = vec2<f32>(0.0);
        if (u.arrow_packed_side == 1u) {        // Top
            q = vec2<f32>(rel.x - u.arrow_offset_px, -(rel.y + u.half_size.y));
        } else if (u.arrow_packed_side == 2u) { // Bottom
            q = vec2<f32>(rel.x - u.arrow_offset_px, (rel.y - u.half_size.y));
        } else if (u.arrow_packed_side == 3u) { // Left
            q = vec2<f32>(rel.y - u.arrow_offset_px, -(rel.x + u.half_size.x));
        } else {                                // Right
            q = vec2<f32>(rel.y - u.arrow_offset_px, (rel.x - u.half_size.x));
        }
        let d_arrow = sd_rounded_popover_arrow(q, arrow_w, arrow_h, tip_r, s);
        return smin_quad(d_body, d_arrow, neck_k);
    }

    // For full stadium capsules (r >= min_half - 0.5), preserve crisp semicircular caps;
    // otherwise apply continuous superellipse smoothing controlled by `squircle_n`.
    let sx = clamp(aux.jelly_deform.x, 0.65, 1.45);
    let sy = clamp(aux.jelly_deform.y, 0.65, 1.45);
    let sh = clamp(aux.jelly_deform.z, -0.35, 0.35);
    let q_unsh = vec2<f32>(rel.x - sh * rel.y, rel.y);
    let q_jelly = vec2<f32>(q_unsh.x / sx, q_unsh.y / sy);

    let cap_fade = clamp((min_half - r) / max(min_half * 0.20, 1.0), 0.0, 1.0);
    let n_eff = mix(2.0, max(u.squircle_n, 2.0), cap_fade);
    let e_reach = mix(r, min(r * 1.25, min_half), clamp((n_eff - 2.0) / 2.0, 0.0, 1.0));
    let d_main = sd_superellipse_ln(q_jelly, u.half_size, e_reach, n_eff) * min(sx, sy);

    if (aux.merge_orb.w > 0.5 && aux.merge_orb.z > 0.5) {
        let d_orb = length(p_px - aux.merge_orb.xy) - aux.merge_orb.z;
        return smin_quad(d_main, d_orb, aux.merge_orb.w);
    }
    return d_main;
}

// ---------- Exact 5-Profile Analytic Height z(u) and Derivative dz/du ----------

fn smootherstep_deriv(u_in: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    let omt = 1.0 - t;
    let s = t * t * t * (10.0 - 15.0 * t + 6.0 * t * t);
    let ds = 30.0 * t * t * omt * omt;
    return vec2<f32>(s, ds);
}

fn eval_convex_squircle(u_in: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    let w = 1.0 - t;
    let w2 = w * w;
    let m = max(1.0 - w2 * w2, 1e-4);
    let z = pow(m, 0.25);
    let dz = select((w2 * w) / pow(m, 0.75), 0.0, t >= 1.0);
    return vec2<f32>(z, dz);
}

fn eval_surface_profile(mode: u32, u_in: f32, lip_mix: f32) -> vec2<f32> {
    let t = clamp(u_in, 0.0, 1.0);
    switch (mode) {
        case 0u: { // ConvexCircle
            let m = max(2.0 * t - t * t, 1e-4);
            let z = sqrt(m);
            let dz = select((1.0 - t) / z, 0.0, t >= 1.0);
            return vec2<f32>(z, dz);
        }
        case 1u: { // ConvexSquircle
            return eval_convex_squircle(t);
        }
        case 2u: { // ConcaveBevel
            let m = max(1.0 - t * t, 1e-3);
            let rt = sqrt(m);
            let z = 1.0 - rt;
            let dz = (t / rt) * (1.0 - step(0.999, t));
            return vec2<f32>(z, dz);
        }
        case 3u: { // DivergingLens
            let sd = smootherstep_deriv(t);
            return vec2<f32>(1.0 - 0.80 * sd.x, -0.80 * sd.y);
        }
        default: { // Lip (4u)
            let sq = eval_convex_squircle(t);
            let sd = smootherstep_deriv(t);
            let k = 0.40 * lip_mix;
            let g = 1.0 - k * sd.x;
            let dg = -k * sd.y;
            return vec2<f32>(sq.x * g, sq.y * g + sq.x * dg);
        }
    }
}

fn eval_snell_shift(n_out: vec2<f32>, z: f32, dz_du: f32, ch_ior: f32) -> vec2<f32> {
    let slope = (u.glass_thickness_px / max(u.bezel_width_px, 1.0)) * dz_du;
    let n_3d = normalize(vec3<f32>(n_out * slope, 1.0));
    let i_vec = vec3<f32>(0.0, 0.0, -1.0);
    let eta = 1.0 / max(ch_ior, 1.0);
    let r_vec = refract(i_vec, n_3d, eta);
    let z_h = u.glass_thickness_px * z;
    // Exact 3D Snell sign law: r_vec.xy already carries the inward `-` sign when dz_du > 0!
    return (r_vec.xy / max(-r_vec.z, 1e-4)) * z_h;
}

// Perceptual Turbo/Inferno heatmap ramp for `ShaderDebugView::UvShiftHeatmap`.
fn turbo_heatmap(t_in: f32) -> vec3<f32> {
    let t = clamp(t_in, 0.0, 1.0);
    if (t <= 0.004) {
        return vec3<f32>(0.0, 0.0, 0.0);
    }
    let c0 = vec3<f32>(0.06, 0.08, 0.36);
    let c1 = vec3<f32>(0.05, 0.62, 0.92);
    let c2 = vec3<f32>(0.36, 0.94, 0.45);
    let c3 = vec3<f32>(0.99, 0.78, 0.12);
    let c4 = vec3<f32>(0.96, 0.22, 0.14);
    if (t < 0.25) {
        return mix(c0, c1, t / 0.25);
    } else if (t < 0.50) {
        return mix(c1, c2, (t - 0.25) / 0.25);
    } else if (t < 0.75) {
        return mix(c2, c3, (t - 0.50) / 0.25);
    }
    return mix(c3, c4, (t - 0.75) / 0.25);
}

@fragment
fn fs_liquid_glass(in: VOut) -> @location(0) vec4<f32> {
    let frag_px = in.pos.xy;
    let base_uv = clamp(frag_px / max(u.viewport_size, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let bg_sharp = textureSampleLevel(sharp_tex, linear_smp, base_uv, 0.0);

    let dark_mode = aux.flags.x > 0.5;
    let reduce_trans = aux.flags.y > 0.5;
    let presence = clamp(aux.flags.z, 0.0, 1.0);
    let s = max(aux.flags.w, 1.0);

    let d = eval_shape_sdf(frag_px);
    let cov = clamp(0.5 - d, 0.0, 1.0);

    // Debug View 1: SDF Iso-Contours across the full stage (interior cyan, exterior amber, d=0 white).
    if (u.debug_view == 1u) {
        let ring_step = 6.0 * s;
        let mod_d = abs(d) % ring_step;
        let ring = smoothstep(1.3, 0.0, min(mod_d, ring_step - mod_d));
        let zero_line = smoothstep(1.5, 0.0, abs(d));
        let inside_col = vec3<f32>(0.06, 0.24, 0.34);
        let outside_col = vec3<f32>(0.10, 0.09, 0.12);
        var col = select(outside_col, inside_col, d < 0.0);
        let iso_tint = select(vec3<f32>(0.95, 0.58, 0.18), vec3<f32>(0.22, 0.88, 0.96), d < 0.0);
        col = mix(col, iso_tint, ring * 0.78);
        col = mix(col, vec3<f32>(1.0, 1.0, 1.0), zero_line);
        return vec4<f32>(col, 1.0);
    }

    // Smooth resting solid white capsule knob at `presence == 0.0` (e.g. Switch/Slider at rest).
    var rest_rgb = bg_sharp.rgb;
    if (aux.rest_knob.z > 0.5) {
        let rk_rel = frag_px - aux.rest_knob.xy;
        let rk_r = min(aux.rest_knob.z, aux.rest_knob.w);
        let rk_d = sd_rounded_box(rk_rel, aux.rest_knob.zw, rk_r);
        let rk_cov = clamp(0.5 - rk_d, 0.0, 1.0);
        let rk_sh_d = sd_rounded_box(rk_rel - vec2<f32>(0.0, 2.0 * s), aux.rest_knob.zw, rk_r);
        let rk_sh = exp(-max(rk_sh_d, 0.0) / (4.0 * s)) * 0.16 * (1.0 - rk_cov);
        rest_rgb = rest_rgb * (1.0 - rk_sh);
        rest_rgb = mix(rest_rgb, vec3<f32>(1.0, 1.0, 1.0), rk_cov);
    }

    // Subtle elevation drop shadow + optional 0.5 DIP outer dark contour ring strictly outside (`d > 0`).
    // Evaluated continuously without any `presence > 0.01` branch and blended linearly via `presence`.
    var active_bg = bg_sharp.rgb;
    if (u.debug_view == 0u && u.specular_opacity > 0.001) {
        let sh_d = eval_shape_sdf(frag_px - vec2<f32>(0.0, 4.0 * s));
        if (sh_d > -1.0) {
            let sh_a = exp(-pow(max(sh_d, 0.0) / (7.5 * s), 1.35)) * select(0.16, 0.34, dark_mode) * (1.0 - cov);
            active_bg = active_bg * (1.0 - sh_a);
        }
        let ring_a = aux.vibrancy_and_bezel.y;
        if (ring_a > 0.001 && d > -0.5 && d < 1.5 * s) {
            let ring_w = 0.5 * s;
            let outer_ring = clamp(0.5 - abs(d - ring_w * 0.5) + ring_w * 0.5, 0.0, 1.0) * (1.0 - cov);
            active_bg = active_bg * (1.0 - outer_ring * ring_a);
        }
    }

    if (cov <= 0.0) {
        if (u.debug_view == 2u) {
            return vec4<f32>(bg_sharp.rgb * 0.20, 1.0);
        }
        if (u.debug_view == 3u || u.debug_view == 4u) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        return vec4<f32>(mix(rest_rgb, active_bg, presence), 1.0);
    }

    // Reduce Transparency accessibility mode: opaque >= 0.96 high-contrast matte, zero blur/refraction.
    if (reduce_trans && u.debug_view == 0u) {
        let matte_rgb = select(vec3<f32>(0.96, 0.96, 0.98), vec3<f32>(0.15, 0.16, 0.20), dark_mode);
        let rim_w = 1.25 * s;
        let rim = clamp(0.5 - abs(d + rim_w * 0.5) + rim_w * 0.5, 0.0, 1.0);
        let rim_col = select(vec3<f32>(0.12, 0.14, 0.18), vec3<f32>(0.88, 0.90, 0.96), dark_mode);
        let solid = mix(matte_rgb, rim_col, rim * 0.55);
        let active_rt = mix(active_bg, solid, 0.97 * cov);
        return vec4<f32>(mix(rest_rgb, active_rt, presence), 1.0);
    }

    // Central-difference 2D SDF unit outward normal `n_out = normalize(grad d)`.
    let eps = 0.5;
    let gx = eval_shape_sdf(frag_px + vec2<f32>(eps, 0.0)) - eval_shape_sdf(frag_px - vec2<f32>(eps, 0.0));
    let gy = eval_shape_sdf(frag_px + vec2<f32>(0.0, eps)) - eval_shape_sdf(frag_px - vec2<f32>(0.0, eps));
    let g_len = length(vec2<f32>(gx, gy));
    let n_out = select(vec2<f32>(0.0, 0.0), vec2<f32>(gx, gy) / g_len, g_len > 1e-5);

    let u_bezel = clamp((-d) / max(u.bezel_width_px, 1.0), 0.0, 1.0);
    let prof = eval_surface_profile(u.profile_mode, u_bezel, u.lip_mix);
    let z = prof.x;
    let dz_du = prof.y;

    let slope = (u.glass_thickness_px / max(u.bezel_width_px, 1.0)) * dz_du;
    let n_3d = normalize(vec3<f32>(n_out * slope, 1.0));

    // Debug View 2: 3D Surface Normal RGB Map.
    if (u.debug_view == 2u) {
        let n_rgb = n_3d * 0.5 + vec3<f32>(0.5);
        return vec4<f32>(mix(bg_sharp.rgb * 0.20, n_rgb, cov * presence), 1.0);
    }

    // Cauchy RGB three-channel IOR & exact 3D Snell refraction shifts.
    let no_disp = u.dispersion <= 1e-6;
    let ior_g = max(u.ior, 1.0);
    let ior_r = select(max(ior_g - u.dispersion, 1.001), ior_g, no_disp);
    let ior_b = ior_g + max(u.dispersion, 0.0);

    let shift_r = eval_snell_shift(n_out, z, dz_du, ior_r);
    let shift_g = eval_snell_shift(n_out, z, dz_du, ior_g);
    let shift_b = eval_snell_shift(n_out, z, dz_du, ior_b);

    // Debug View 3: UV Displacement Magnitude Heatmap (Turbo ramp; zero shift & Lip z'=0 ring = pure black).
    if (u.debug_view == 3u) {
        let mag = length(shift_g);
        let norm_mag = mag / max(u.glass_thickness_px * 0.40, 4.0);
        // Suppress sub-0.35px displacement to pure black so Lip's z'(u)=0 peak forms a crisp dark ring
        // separating the bright outer magnifying meniscus from the inner contracting trough.
        let zero_gate = smoothstep(0.05, 0.16, norm_mag);
        let hm = turbo_heatmap(clamp(norm_mag * 1.18, 0.0, 1.0)) * zero_gate;
        return vec4<f32>(hm * cov * presence, 1.0);
    }

    let uv_r = clamp((frag_px + shift_r) / max(u.viewport_size, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let uv_g = clamp((frag_px + shift_g) / max(u.viewport_size, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let uv_b = clamp((frag_px + shift_b) / max(u.viewport_size, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));

    let sharp_rgb = vec3<f32>(
        textureSampleLevel(sharp_tex, linear_smp, uv_r, 0.0).r,
        textureSampleLevel(sharp_tex, linear_smp, uv_g, 0.0).g,
        textureSampleLevel(sharp_tex, linear_smp, uv_b, 0.0).b,
    );
    var refracted_rgb = sharp_rgb;
    if (u.frost_mix > 1e-4) {
        let blur_rgb = vec3<f32>(
            textureSampleLevel(blur_tex, linear_smp, uv_r, 0.0).r,
            textureSampleLevel(blur_tex, linear_smp, uv_g, 0.0).g,
            textureSampleLevel(blur_tex, linear_smp, uv_b, 0.0).b,
        );
        refracted_rgb = mix(sharp_rgb, blur_rgb, clamp(u.frost_mix, 0.0, 1.0));
    }

    // Optional Vibrancy saturation boost (Tier 2 Dark 1.5x) before body tint composite.
    let vib_sat = aux.vibrancy_and_bezel.x;
    if (vib_sat > 1.001) {
        let luma_v = dot(refracted_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        refracted_rgb = clamp(
            vec3<f32>(luma_v) + (refracted_rgb - vec3<f32>(luma_v)) * vib_sat,
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        );
    }

    // Body tint (custom smoked/frosted RGB when `aux.tint_rgba.w > 0.5`, else colorless crystal lens;
    // for IOR=1.0 air-identity test, tint_alpha = 0.0 -> zero tint!).
    let default_tint = select(vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(0.96, 0.98, 1.0), dark_mode);
    let tint_col = select(default_tint, aux.tint_rgba.rgb, aux.tint_rgba.w > 0.5);
    var col = mix(refracted_rgb, tint_col, clamp(u.tint_alpha, 0.0, 1.0));
    // Optional subtle smoked surface sheen (`Input` Dark +white@0.07 / Light +black@0.04).
    let sheen_a = aux.vibrancy_and_bezel.z;
    if (sheen_a > 0.001) {
        let sheen_rgb = vec3<f32>(aux.vibrancy_and_bezel.w);
        col = mix(col, sheen_rgb, clamp(sheen_a, 0.0, 1.0));
    }

    // Ambient-saturated directional clear-coat specular + opposite diagonal rim + 0.5pt contour.
    var spec_add = vec3<f32>(0.0);
    if (u.specular_opacity > 1e-4) {
        let luma = dot(refracted_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let sat_rgb = max(vec3<f32>(luma) + (refracted_rgb - vec3<f32>(luma)) * u.specular_saturation, vec3<f32>(0.0));
        let spec_col = mix(vec3<f32>(1.0), clamp(sat_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 0.42);

        let l_angle = u.light_angle_rad + aux.jelly_deform.w;
        let l_dir = vec2<f32>(cos(l_angle), sin(l_angle));
        let primary_lobe = pow(max(dot(n_out, l_dir), 0.0), u.specular_falloff);
        let opposite_lobe = u.opposite_rim_gain * pow(max(dot(n_out, -l_dir), 0.0), u.specular_falloff + 1.0);
        let rim_band = exp(-pow(u_bezel / 0.24, 2.0));
        let spec_w = (primary_lobe + opposite_lobe) * rim_band * u.specular_opacity;

        let stroke_w = 0.5 * s;
        let inner_rim = clamp(0.5 - abs(d + stroke_w * 0.5) + stroke_w * 0.5, 0.0, 1.0)
            * (0.14 + 0.48 * (primary_lobe + opposite_lobe))
            * u.specular_opacity;

        spec_add = spec_col * (spec_w + inner_rim);
    }

    // Debug View 4: Pure Specular & Rim Mask over black.
    if (u.debug_view == 4u) {
        return vec4<f32>(clamp(spec_add * cov * presence, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }

    // Plus Lighter additive clear-coat composite + crisp 0.5pt light-mode edge definition.
    col = clamp(col + spec_add, vec3<f32>(0.0), vec3<f32>(1.0));
    if (!dark_mode && u.specular_opacity > 1e-4) {
        let stroke_w = 0.5 * s;
        let edge_mask = clamp(0.5 - abs(d + stroke_w * 0.5) + stroke_w * 0.5, 0.0, 1.0);
        col = max(col - vec3<f32>(edge_mask * 0.11 * u.specular_opacity), vec3<f32>(0.0));
    }
    let active_rgb = mix(active_bg, col, cov);
    let out_rgb = mix(rest_rgb, active_rgb, presence);
    return vec4<f32>(out_rgb, 1.0);
}

// ---------------------------------------------------------------------------
// Pass 3: True `FilterMode::Nearest` 4x Texel Loupe (90x90 px -> 360x360 px)
// ---------------------------------------------------------------------------

struct LoupeUniforms {
    crop_min_uv: vec2<f32>,
    crop_span_uv: vec2<f32>,
    out_size_px: vec2<f32>,
    src_crop_px: vec2<f32>,
};

@group(0) @binding(0) var loupe_src_tex: texture_2d<f32>;
@group(0) @binding(1) var nearest_smp: sampler;
@group(0) @binding(2) var<uniform> loupe_u: LoupeUniforms;

@fragment
fn fs_loupe_nearest(in: VOut) -> @location(0) vec4<f32> {
    let src_uv = clamp(loupe_u.crop_min_uv + in.uv * loupe_u.crop_span_uv, vec2<f32>(0.0), vec2<f32>(1.0));
    var col = textureSampleLevel(loupe_src_tex, nearest_smp, src_uv, 0.0).rgb;

    // Exact 1px subtle texel grid at 4x magnification boundaries (`out_px % 4 == 0`).
    let px = floor(in.pos.xy);
    let cell = loupe_u.out_size_px / max(loupe_u.src_crop_px, vec2<f32>(1.0));
    let gx = px.x - floor(px.x / cell.x) * cell.x;
    let gy = px.y - floor(px.y / cell.y) * cell.y;
    if (gx < 1.0 || gy < 1.0) {
        let luma = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
        let grid_col = select(vec3<f32>(1.0), vec3<f32>(0.0), luma > 0.55);
        col = mix(col, grid_col, 0.11);
    }

    // Crisp center crosshair leaving a 5px clear window around the center texel.
    let center = floor(loupe_u.out_size_px * 0.5);
    let dx = abs(px.x - center.x);
    let dy = abs(px.y - center.y);
    let on_cross_x = (dy < 1.0) && (dx >= 4.0) && (dx <= 16.0);
    let on_cross_y = (dx < 1.0) && (dy >= 4.0) && (dy <= 16.0);
    let on_box = ((dx == 3.0 && dy <= 3.0) || (dy == 3.0 && dx <= 3.0));
    if (on_cross_x || on_cross_y || on_box) {
        col = mix(col, vec3<f32>(0.15, 0.92, 1.0), 0.85);
    }

    return vec4<f32>(col, 1.0);
}
