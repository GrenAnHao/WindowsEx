// Explicit-uniform single-pass 3D Stage Manager window card shader (free of matrix transposition).
// Zero VertexBuffer: vertex_index 0..4 TriangleStrip with shadow_margin apron,
// un-divided homogeneous clip_pos (true perspective-correct UV interpolation),
// analytical SDF fwidth 1px AA + 1px Liquid Glass directional rim + exponential soft shadow.

struct CardUniforms {
    view_persp: vec4<f32>,       // (view_w, view_h, perspective_d, edge_sign)
    pivot_trans: vec4<f32>,      // (pivot_x, pivot_y, group_tx, group_ty)
    scale_rot_margin: vec4<f32>, // (group_scale, rot_y_rad, shadow_margin, corner_radius)
    card_center_mode: vec4<f32>, // (cx, cy, cz, is_badge)
    card_size_look: vec4<f32>,   // (card_w, card_h, dim_alpha, border_alpha)
    alpha_flags: vec4<f32>,      // (shadow_alpha, opacity, has_thumb, dark_mode)
    extra_flags: vec4<f32>,      // (reduce_transparency, unused, unused, unused)
};

@group(0) @binding(0) var<uniform> u: CardUniforms;
@group(0) @binding(1) var win_tex: texture_2d<f32>;
@group(0) @binding(2) var win_smp: sampler;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_card_3d(@builtin(vertex_index) vid: u32) -> VsOut {
    let cx = select(-1.0, 1.0, (vid & 1u) != 0u);
    let cy = select(-1.0, 1.0, (vid & 2u) != 0u);

    let card_size = u.card_size_look.xy;
    let half_card = card_size * 0.5;
    let margin = u.scale_rot_margin.z;
    let expanded_half = half_card + vec2<f32>(margin, margin);
    let local_pos = vec2<f32>(cx * expanded_half.x, cy * expanded_half.y);

    let g_scale = u.scale_rot_margin.x;
    let rel = vec3<f32>(
        (u.card_center_mode.x + local_pos.x - u.pivot_trans.x) * g_scale,
        (u.card_center_mode.y + local_pos.y - u.pivot_trans.y) * g_scale,
        u.card_center_mode.z * g_scale,
    );

    let c = cos(u.scale_rot_margin.y);
    let s = sin(u.scale_rot_margin.y);
    let x_rot = rel.x * c + rel.z * s;
    let y_rot = rel.y;
    let z_rot = -rel.x * s + rel.z * c;

    let persp = max(u.view_persp.z, 60.0);
    let w_p = max(0.18, 1.0 - z_rot / persp);
    let x_scr_w = (u.pivot_trans.x + u.pivot_trans.z) * w_p + x_rot;
    let y_scr_w = (u.pivot_trans.y + u.pivot_trans.w) * w_p + y_rot;

    let vw = max(u.view_persp.x, 1.0);
    let vh = max(u.view_persp.y, 1.0);

    var out: VsOut;
    out.clip_pos = vec4<f32>(
        (x_scr_w / vw) * 2.0 - w_p,
        w_p - (y_scr_w / vh) * 2.0,
        0.5 * w_p,
        w_p,
    );
    out.local_pos = local_pos;
    out.uv = (local_pos + half_card) / max(card_size, vec2<f32>(1.0, 1.0));
    return out;
}

fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let rad = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(rad, rad);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rad;
}

@fragment
fn fs_card_3d(in: VsOut) -> @location(0) vec4<f32> {
    let is_badge = u.card_center_mode.w;
    let opacity = u.alpha_flags.y;
    if is_badge >= 0.5 {
        let uv = in.uv;
        let in_b = step(0.0, uv.x) * step(uv.x, 1.0) * step(0.0, uv.y) * step(uv.y, 1.0);
        let icon_col = textureSample(win_tex, win_smp, clamp(uv, vec2<f32>(0.002), vec2<f32>(0.998))) * in_b;
        let sh_uv = uv - vec2<f32>(0.0, 0.08);
        let sh_in = step(0.0, sh_uv.x) * step(sh_uv.x, 1.0) * step(0.0, sh_uv.y) * step(sh_uv.y, 1.0);
        let sh_a = textureSampleLevel(
            win_tex,
            win_smp,
            clamp(sh_uv, vec2<f32>(0.002), vec2<f32>(0.998)),
            2.2,
        ).a * sh_in * 0.48;
        let fg = vec4<f32>(icon_col.rgb * icon_col.a, icon_col.a);
        let sh = vec4<f32>(0.0, 0.0, 0.0, sh_a);
        return (fg + sh * (1.0 - fg.a)) * opacity;
    }

    let card_size = u.card_size_look.xy;
    let half_card = card_size * 0.5;
    let radius = u.scale_rot_margin.w;
    let dist = sd_rounded_box(in.local_pos, half_card, radius);
    let aa = max(fwidth(dist), 0.001);
    let hard_mask = 1.0 - smoothstep(-aa * 0.55, aa * 0.55, dist);

    let shadow_dist = sd_rounded_box(
        in.local_pos - vec2<f32>(0.0, 5.0),
        half_card,
        radius + 2.0,
    );
    let margin = max(u.scale_rot_margin.z, 8.0);
    let apron_fade = 1.0 - smoothstep(margin - 7.0, margin - 1.0, max(dist, 0.0));
    let shadow_alpha = u.alpha_flags.x;
    let shadow_raw = exp(-max(shadow_dist, 0.0) * 0.145) * shadow_alpha * apron_fade;
    let shadow_a = select(shadow_raw, 0.0, shadow_raw < 0.008);

    let clamped_uv = clamp(in.uv, vec2<f32>(0.001), vec2<f32>(0.999));
    let tex_col = textureSample(win_tex, win_smp, clamped_uv);

    let grad_y = clamp(in.local_pos.y / max(card_size.y, 1.0) + 0.5, 0.0, 1.0);
    let dark_mode = step(0.5, u.alpha_flags.w);
    let reduce_trans = step(0.5, u.extra_flags.x);
    let glass_top = mix(vec3<f32>(0.93, 0.95, 0.98), vec3<f32>(0.24, 0.27, 0.34), dark_mode);
    let glass_bot = mix(vec3<f32>(0.84, 0.87, 0.92), vec3<f32>(0.15, 0.17, 0.23), dark_mode);
    let glass_fallback = mix(glass_top, glass_bot, grad_y);

    let has_thumb = step(0.5, u.alpha_flags.z);
    let opaque_backing = mix(vec3<f32>(0.95, 0.96, 0.98), vec3<f32>(0.16, 0.18, 0.23), dark_mode);
    let backing = mix(glass_fallback, opaque_backing, reduce_trans);
    let thumb_rgb = tex_col.rgb + backing * (1.0 - tex_col.a);
    var rgb = mix(backing, thumb_rgb, has_thumb);
    rgb = mix(rgb, vec3<f32>(0.02, 0.03, 0.06), clamp(u.card_size_look.z, 0.0, 1.0));

    let rt_alpha = mix(mix(0.88, 0.98, reduce_trans), 1.0, max(has_thumb, reduce_trans));
    let card_mask = hard_mask * rt_alpha;
    let inner_band = smoothstep(-aa * 1.65, -aa * 0.35, dist) * card_mask;
    let outer_hairline = smoothstep(-aa * 0.95, -aa * 0.12, dist) * card_mask;
    let edge_sign = u.view_persp.w;
    let border_alpha = max(u.card_size_look.w, reduce_trans * 0.65);
    let light_dir = clamp(
        0.68 - 0.35 * (in.local_pos.y / max(half_card.y, 1.0))
            - 0.15 * edge_sign * (in.local_pos.x / max(half_card.x, 1.0)),
        0.18,
        1.0,
    );
    let rim_col = mix(vec3<f32>(0.08, 0.10, 0.15), vec3<f32>(1.0), dark_mode);
    let rim_strength = mix(
        outer_hairline * max(border_alpha * 0.42, 0.16 + reduce_trans * 0.14),
        inner_band * border_alpha * light_dir,
        dark_mode,
    );
    rgb = mix(rgb, rim_col, clamp(rim_strength, 0.0, 1.0));

    let card_premul = vec4<f32>(rgb * card_mask, card_mask);
    let shadow_premul = vec4<f32>(0.0, 0.0, 0.0, shadow_a) * (1.0 - hard_mask);
    return (card_premul + shadow_premul) * opacity;
}
