// Non-invasive macOS 27 Mipmapped Squircle Icon pass (`squircle_icon.wgsl`).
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

struct SquircleIconUniform {
    // [half_extent_frac, inner_rim_px, inner_rim_alpha, presence]
    params: vec4<f32>,
    // [srgb_blend (0/1), apply_squircle_mask (0/1), scale, lod_bias]
    style: vec4<f32>,
};

@group(0) @binding(0) var icon_tex: texture_2d<f32>;
@group(0) @binding(1) var icon_samp: sampler;
@group(0) @binding(2) var<uniform> frame: SlotFrameUniform;
@group(0) @binding(3) var<uniform> u: SquircleIconUniform;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) fade: vec4<u32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = frame.rect.xy - vec2<f32>(2.0) + corner * (frame.rect.zw + vec2<f32>(4.0));
    let size_px = frame.projection.zw;
    let local = p - frame.projection.xy;
    var o: VOut;
    o.pos = vec4<f32>(local.x / size_px.x * 2.0 - 1.0, 1.0 - local.y / size_px.y * 2.0, 0.0, 1.0);
    o.rect = frame.rect;
    o.clip = frame.clip;
    o.fade = frame.fade;
    return o;
}

fn to_srgb_ch(x: f32) -> f32 {
    let c = max(x, 0.0);
    return select(1.055 * pow(c, 1.0 / 2.4) - 0.055, c * 12.92, c <= 0.0031308);
}

fn to_srgb3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_srgb_ch(c.r), to_srgb_ch(c.g), to_srgb_ch(c.b));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + frame.projection.xy;
    let size_px = max(in.rect.zw, vec2<f32>(1.0));
    let uv = (p - in.rect.xy) / size_px;
    // Explicit LOD with tunable negative sharpening bias so 256px sources stay crisp at Dock
    // icon sizes while eliminating shimmering via Lanczos3 mip levels.
    let tex_dim = vec2<f32>(textureDimensions(icon_tex, 0));
    let ratio = max(tex_dim.x / size_px.x, tex_dim.y / size_px.y);
    let max_lod = max(f32(textureNumLevels(icon_tex)) - 1.0, 0.0);
    let lod = clamp(log2(max(ratio, 1e-4)) + u.style.w, 0.0, max_lod);
    let tex = textureSampleLevel(icon_tex, icon_samp, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), lod);

    let clip_a = clip_alpha_stops(p, in.clip, in.fade, frame.param0.zw);
    let presence = clamp(u.params.w, 0.0, 1.0);
    if (clip_a <= 0.0 || presence <= 0.0) { discard; }

    let half_px = size_px * 0.5;
    let rel = p - (in.rect.xy + half_px);
    let d_rect = sd_rounded(rel, half_px, vec4<f32>(0.0));
    let rect_cov = smoothstep(0.65, -0.65, d_rect);

    var pm = tex;
    var cov = rect_cov * presence * clip_a;

    if (u.style.y > 0.5) {
        let half_frac = clamp(u.params.x, 0.5, 1.0);
        let a_px = max(half_px * half_frac, vec2<f32>(1.0));
        let u_n = abs(rel) / a_px;
        let u2 = u_n * u_n;
        let u4 = u2 * u2;
        let f_val = u4.x + u4.y - 1.0;
        let grad = vec2<f32>(
            (4.0 * u2.x * u_n.x) / a_px.x,
            (4.0 * u2.y * u_n.y) / a_px.y,
        );
        let dist_px = f_val / max(length(grad), 1e-4);
        let edge_cov = smoothstep(0.65, -0.65, dist_px);
        cov = cov * edge_cov;

        let rim_px = max(u.params.y, 0.0);
        let rim_a_cfg = clamp(u.params.z, 0.0, 1.0);
        if (rim_px > 0.0 && rim_a_cfg > 0.0) {
            let rim_band = smoothstep(0.0, -0.65, dist_px) * smoothstep(-rim_px - 0.65, -rim_px, dist_px);
            let art_presence = smoothstep(0.35, 0.85, tex.a);
            let rim_a = rim_a_cfg * rim_band * art_presence;
            pm = vec4<f32>(
                vec3<f32>(rim_a) + pm.rgb * (1.0 - rim_a),
                rim_a + pm.a * (1.0 - rim_a),
            );
        }
    }

    pm = pm * cov;
    if (pm.a <= 1e-5) { discard; }

    if (u.style.x > 0.5) {
        let lin_straight = clamp(pm.rgb / max(pm.a, 1e-5), vec3<f32>(0.0), vec3<f32>(1.0));
        let srgb_straight = to_srgb3(lin_straight);
        return vec4<f32>(srgb_straight * pm.a, pm.a);
    }
    return pm;
}
