// Explicit-uniform instanced positive-depth App Icon badge shader over 128x128x64 Texture2DArray.
// Shares exact explicit 3D single-axis perspective math with `card_3d.wgsl`.

struct BadgeGroupUniforms {
    view_persp: vec4<f32>,  // (view_w, view_h, perspective_d, edge_sign)
    pivot_trans: vec4<f32>, // (pivot_x, pivot_y, group_tx, group_ty)
    scale_rot: vec4<f32>,   // (group_scale, rot_y_rad, 0.0, 0.0)
};

struct BadgeInstance {
    center_and_size: vec4<f32>, // (cx, cy, cz, size_dip)
    icon_params: vec4<f32>,     // (slice_idx, opacity, pad_ratio (0.14), unused)
};

@group(0) @binding(0) var<uniform> g: BadgeGroupUniforms;
@group(0) @binding(1) var<storage, read> instances: array<BadgeInstance>;
@group(0) @binding(2) var icon_array: texture_2d_array<f32>;
@group(0) @binding(3) var icon_smp: sampler;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) slice_idx: u32,
    @location(2) @interpolate(flat) opacity: f32,
};

@vertex
fn vs_badge_icon(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> VsOut {
    let inst = instances[iid];
    let cx_corner = select(-1.0, 1.0, (vid & 1u) != 0u);
    let cy_corner = select(-1.0, 1.0, (vid & 2u) != 0u);

    let size_dip = inst.center_and_size.w;
    let pad = inst.icon_params.z;
    let span_scale = 1.0 + 2.0 * pad;
    let half_expanded = 0.5 * size_dip * span_scale;
    let local_xy = vec2<f32>(cx_corner * half_expanded, cy_corner * half_expanded);

    let g_scale = g.scale_rot.x;
    let rel = vec3<f32>(
        (inst.center_and_size.x + local_xy.x - g.pivot_trans.x) * g_scale,
        (inst.center_and_size.y + local_xy.y - g.pivot_trans.y) * g_scale,
        inst.center_and_size.z * g_scale,
    );

    let c = cos(g.scale_rot.y);
    let s = sin(g.scale_rot.y);
    let x_rot = rel.x * c + rel.z * s;
    let y_rot = rel.y;
    let z_rot = -rel.x * s + rel.z * c;

    let persp = max(g.view_persp.z, 60.0);
    let w_p = max(0.18, 1.0 - z_rot / persp);
    let x_scr_w = (g.pivot_trans.x + g.pivot_trans.z) * w_p + x_rot;
    let y_scr_w = (g.pivot_trans.y + g.pivot_trans.w) * w_p + y_rot;

    let vw = max(g.view_persp.x, 1.0);
    let vh = max(g.view_persp.y, 1.0);

    var out: VsOut;
    out.clip_pos = vec4<f32>(
        (x_scr_w / vw) * 2.0 - w_p,
        w_p - (y_scr_w / vh) * 2.0,
        0.5 * w_p,
        w_p,
    );
    out.uv = vec2<f32>(
        0.5 + cx_corner * (0.5 + pad),
        0.5 + cy_corner * (0.5 + pad),
    );
    out.slice_idx = u32(max(inst.icon_params.x, 0.0));
    out.opacity = inst.icon_params.y;
    return out;
}

@fragment
fn fs_badge_icon(in: VsOut) -> @location(0) vec4<f32> {
    let clamped_uv = clamp(in.uv, vec2<f32>(0.002), vec2<f32>(0.998));
    let main_sample = textureSample(icon_array, icon_smp, clamped_uv, i32(in.slice_idx));

    let sh_uv = in.uv - vec2<f32>(0.0, 0.08);
    let clamped_sh_uv = clamp(sh_uv, vec2<f32>(0.002), vec2<f32>(0.998));
    let sh_sample = textureSampleLevel(icon_array, icon_smp, clamped_sh_uv, i32(in.slice_idx), 2.2);

    let main_in = step(vec2<f32>(0.0), in.uv) * step(in.uv, vec2<f32>(1.0));
    let main_mask = main_in.x * main_in.y;

    let sh_in = step(vec2<f32>(0.0), sh_uv) * step(sh_uv, vec2<f32>(1.0));
    let sh_bounds_mask = sh_in.x * sh_in.y;

    let sh_a = sh_sample.a * sh_bounds_mask * 0.48 * in.opacity;
    let main_pm = main_sample * main_mask * in.opacity;
    let out_a = main_pm.a + sh_a * (1.0 - main_pm.a);
    return vec4<f32>(main_pm.rgb, out_a);
}
