// SPDX-License-Identifier: Apache-2.0
// Depth-only shadow pass. `model.params.x` selects cascade 0 or 1.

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

struct Model {
    model: mat4x4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> model: Model;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
};

@vertex
fn vs_main(input: VsIn) -> @builtin(position) vec4<f32> {
    let world = model.model * vec4<f32>(input.position, 1.0);
    if (model.params.x > 0.5) {
        return globals.shadow_cascade1 * world;
    }
    return globals.shadow_cascade0 * world;
}
