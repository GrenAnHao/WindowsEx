// Non-invasive macOS 27 Analytic Radial Dot pass (`analytic_dot.wgsl`).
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

struct AnalyticDotUniform {
    // Straight sRGB color [r, g, b, a].
    rgba: vec4<f32>,
    // [srgb_blend (0/1), scale, presence, reserved]
    style: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: SlotFrameUniform;
@group(0) @binding(1) var<uniform> u: AnalyticDotUniform;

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

fn to_lin_ch(x: f32) -> f32 {
    let c = max(x, 0.0);
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

fn to_lin3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(to_lin_ch(c.r), to_lin_ch(c.g), to_lin_ch(c.b));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + frame.projection.xy;
    let clip_a = clip_alpha_stops(p, in.clip, in.fade, frame.param0.zw);
    let presence = clamp(u.style.z, 0.0, 1.0);
    if (clip_a <= 0.0 || presence <= 0.0) { discard; }

    let half = in.rect.zw * 0.5;
    let radius = min(half.x, half.y);
    if (radius <= 0.0) { discard; }

    let center_px = in.rect.xy + half;
    let d_px = length(p - center_px) - radius;
    let cov = smoothstep(0.70, -0.70, d_px) * clamp(u.rgba.a, 0.0, 1.0) * presence * clip_a;
    if (cov <= 1e-5) { discard; }

    let srgb = clamp(u.rgba.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let out_rgb = select(to_lin3(srgb), srgb, u.style.x > 0.5);
    return vec4<f32>(out_rgb * cov, cov);
}
