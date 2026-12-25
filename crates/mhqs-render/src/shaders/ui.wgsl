// SPDX-License-Identifier: Apache-2.0
// Immediate-mode UI overlay: colored, textured quads with alpha blending.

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
@group(1) @binding(0) var atlas_tex: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(input: VsIn) -> VsOut {
    var out: VsOut;
    let vp = globals.viewport.xy;
    let ndc = vec2<f32>((input.pos.x / vp.x) * 2.0 - 1.0, 1.0 - (input.pos.y / vp.y) * 2.0);
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = input.uv;
    out.color = vec4<f32>(pow(max(input.color.rgb, vec3<f32>(0.0)), vec3<f32>(2.2)), input.color.a);
    return out;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(atlas_tex, atlas_sampler, input.uv, 0.0);
    return vec4<f32>(texel.rgb * input.color.rgb, texel.a * input.color.a);
}
