// Non-invasive macOS 27 Color Picker Wheel (`GRADIENT_ANGULAR`, `121:12520`) (`conic_wheel.wgsl`).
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

struct ConicWheelUniform {
    // [inner_border_alpha, angle_offset_rad, scale, presence]
    params: vec4<f32>,
    // [srgb_blend (0/1), reserved, reserved, reserved]
    style: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: SlotFrameUniform;
@group(0) @binding(1) var<uniform> u: ConicWheelUniform;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) fade: vec4<u32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = frame.rect.xy - vec2<f32>(1.0) + corner * (frame.rect.zw + vec2<f32>(2.0));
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

// Official Apple macOS 27 Color Picker Wheel 6-stop angular gradient (`121:12520`):
// 0.0 #FF0000 -> 0.2 #FB00FF -> 0.4 #00A1FF -> 0.6 #44FF00 -> 0.8 #FFF700 -> 1.0 #FF0000
fn conic_rainbow(theta: f32) -> vec3<f32> {
    let c0 = vec3<f32>(1.0, 0.0, 0.0);               // #FF0000
    let c1 = vec3<f32>(251.0 / 255.0, 0.0, 1.0);     // #FB00FF
    let c2 = vec3<f32>(0.0, 161.0 / 255.0, 1.0);     // #00A1FF
    let c3 = vec3<f32>(68.0 / 255.0, 1.0, 0.0);      // #44FF00
    let c4 = vec3<f32>(1.0, 247.0 / 255.0, 0.0);     // #FFF700
    if (theta < 0.2) {
        return mix(c0, c1, theta * 5.0);
    } else if (theta < 0.4) {
        return mix(c1, c2, (theta - 0.2) * 5.0);
    } else if (theta < 0.6) {
        return mix(c2, c3, (theta - 0.4) * 5.0);
    } else if (theta < 0.8) {
        return mix(c3, c4, (theta - 0.6) * 5.0);
    }
    return mix(c4, c0, (theta - 0.8) * 5.0);
}

// 4-stop center white radial highlight (0.04@1.00, 0.413@0.66, 0.736@0.331, 0.960@0.00).
fn center_highlight(r_norm: f32) -> f32 {
    if (r_norm <= 0.04) {
        return 1.0;
    } else if (r_norm <= 0.413) {
        return mix(1.0, 0.66, (r_norm - 0.04) / (0.413 - 0.04));
    } else if (r_norm <= 0.736) {
        return mix(0.66, 0.331, (r_norm - 0.413) / (0.736 - 0.413));
    } else if (r_norm <= 0.960) {
        return mix(0.331, 0.0, (r_norm - 0.736) / (0.960 - 0.736));
    }
    return 0.0;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy + frame.projection.xy;
    let clip_a = clip_alpha_stops(p, in.clip, in.fade, frame.param0.zw);
    if (clip_a <= 0.0) { discard; }

    let half = in.rect.zw * 0.5;
    let radius = min(half.x, half.y);
    if (radius <= 0.0) { discard; }

    let rel = p - (in.rect.xy + half);
    let dist = length(rel);
    let d = dist - radius;
    let cov = clamp(0.5 - d, 0.0, 1.0) * u.params.w * clip_a;
    if (cov <= 0.0) { discard; }

    let inv_tau = 1.0 / 6.28318530718;
    let ang = atan2(rel.y, rel.x) + u.params.y;
    let theta = fract(ang * inv_tau + 1.0);
    var col = conic_rainbow(theta);

    let r_norm = clamp(dist / radius, 0.0, 1.0);
    let white_a = center_highlight(r_norm);
    col = mix(col, vec3<f32>(1.0), white_a);

    // Crisp 1px inside hairline border (`#000000 @ inner_border_alpha`).
    let border_a = clamp(u.params.x, 0.0, 1.0);
    if (border_a > 0.0) {
        let bw = max(1.0, 0.5 * u.params.z);
        let ring = clamp(0.5 - abs(d + bw * 0.5) + bw * 0.5, 0.0, 1.0);
        col = mix(col, vec3<f32>(0.0), border_a * ring);
    }

    let out_rgb = select(to_lin3(col), col, u.style.x > 0.5);
    return vec4<f32>(out_rgb * cov, cov);
}
