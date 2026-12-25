// SPDX-License-Identifier: Apache-2.0
// Post-processing: SSAO approximation, distance fog, camera motion blur,
// bloom composite, exposure, ACES tonemap and vignette.

struct Globals {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    camera_forward: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    ambient_sky: vec4<f32>,
    ambient_ground: vec4<f32>,
    shadow_cascade0: mat4x4<f32>,
    shadow_cascade1: mat4x4<f32>,
    cascade_splits: vec4<f32>,
    viewport: vec4<f32>,
    near_far: vec4<f32>,
    params: vec4<f32>,
    params2: vec4<f32>,
    point_pos: array<vec4<f32>, 4>,
    point_color: array<vec4<f32>, 4>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var bloom_tex: texture_2d<f32>;
@group(0) @binding(4) var post_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let pos = positions[index];
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return out;
}

fn reconstruct_world(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
    let h = globals.inv_view_proj * vec4<f32>(ndc, 1.0);
    return h.xyz / h.w;
}

fn view_depth(world: vec3<f32>) -> f32 {
    return -(globals.view * vec4<f32>(world, 1.0)).z;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    let uv = input.uv;
    let viewport_size = globals.viewport.xy;
    let pixel = vec2<i32>(clamp(input.clip.xy, vec2<f32>(0.0), viewport_size - vec2<f32>(1.0)));

    var color = textureSampleLevel(hdr_tex, post_sampler, uv, 0.0).rgb;

    let depth_center = textureLoad(depth_tex, pixel, 0);
    let world_center = reconstruct_world(uv, depth_center);
    let z_center = view_depth(world_center);
    let is_sky = depth_center >= 0.99999;

    // Screen-space ambient occlusion around depth discontinuities.
    let ssao_strength = globals.params.y;
    if (ssao_strength > 0.001 && !is_sky) {
        var offsets = array<vec2<f32>, 8>(
            vec2<f32>(2.0, 0.0),
            vec2<f32>(-2.0, 0.0),
            vec2<f32>(0.0, 2.0),
            vec2<f32>(0.0, -2.0),
            vec2<f32>(1.6, 1.6),
            vec2<f32>(-1.6, 1.6),
            vec2<f32>(1.6, -1.6),
            vec2<f32>(-1.6, -1.6),
        );
        let radius_scale = 1.0 + z_center * 0.08;
        var occlusion = 0.0;
        for (var i = 0; i < 8; i = i + 1) {
            let suv = uv + offsets[i] * radius_scale / viewport_size;
            if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0) {
                continue;
            }
            let sp = vec2<i32>(clamp(suv * viewport_size, vec2<f32>(0.0), viewport_size - vec2<f32>(1.0)));
            let d_n = textureLoad(depth_tex, sp, 0);
            if (d_n >= 0.99999) {
                continue;
            }
            let world_n = reconstruct_world(suv, d_n);
            let z_n = view_depth(world_n);
            let diff = z_center - z_n;
            if (diff > 0.03 && diff < 0.45 * radius_scale) {
                occlusion = occlusion + clamp((diff - 0.03) * 3.0, 0.0, 1.0);
            }
        }
        let ao = clamp(1.0 - (occlusion / 8.0) * ssao_strength * 1.5, 0.0, 1.0);
        color = color * ao;
    }

    // Distance fog.
    let fog_density = globals.params.z;
    if (fog_density > 0.0001 && !is_sky) {
        let dist = length(world_center - globals.camera_pos.xyz);
        let fog = 1.0 - exp(-fog_density * max(dist - 1.5, 0.0));
        let fog_color = globals.ambient_sky.rgb * 0.9 + globals.light_color.rgb * 0.08;
        color = mix(color, fog_color, clamp(fog, 0.0, 0.85));
    }

    // Camera motion blur via reprojection of the reconstructed world position.
    let blur_strength = globals.params2.x;
    if (blur_strength > 0.001 && !is_sky) {
        let prev_clip = globals.prev_view_proj * vec4<f32>(world_center, 1.0);
        if (prev_clip.w > 0.0001) {
            let prev_ndc = prev_clip.xyz / prev_clip.w;
            let prev_uv = vec2<f32>(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
            var vel = uv - prev_uv;
            let vlen = length(vel);
            if (vlen > 0.0002) {
                vel = vel * (min(vlen, 0.03) / vlen);
                var acc = color * 0.30;
                for (var i = 1; i <= 4; i = i + 1) {
                    let t = f32(i) / 4.0;
                    acc = acc + textureSampleLevel(hdr_tex, post_sampler, uv - vel * t * blur_strength, 0.0).rgb * 0.175;
                }
                color = acc;
            }
        }
    }

    // Bloom composite.
    let bloom = textureSampleLevel(bloom_tex, post_sampler, uv, 0.0).rgb;
    color = color + bloom * globals.params.x;

    // Exposure + ACES filmic tonemap.
    color = color * globals.near_far.z;
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    let mapped = clamp((color * (a * color + b)) / (color * (c * color + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));

    // Vignette.
    let centered = uv - vec2<f32>(0.5, 0.5);
    let vignette = clamp(1.0 - globals.params.w * dot(centered, centered), 0.0, 1.0);
    let final_color = mapped * vignette;

    return vec4<f32>(final_color, 1.0);
}
