// SPDX-License-Identifier: Apache-2.0
// Bloom: bright-pass downsample + separable Gaussian blur (9-tap).

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;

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

@fragment
fn fs_bright(input: VsOut) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(src_tex));
    let uv = input.uv;
    let c = textureSampleLevel(src_tex, src_sampler, uv + vec2<f32>(-texel.x, -texel.y), 0.0)
        + textureSampleLevel(src_tex, src_sampler, uv + vec2<f32>(texel.x, -texel.y), 0.0)
        + textureSampleLevel(src_tex, src_sampler, uv + vec2<f32>(-texel.x, texel.y), 0.0)
        + textureSampleLevel(src_tex, src_sampler, uv + vec2<f32>(texel.x, texel.y), 0.0);
    let col = c * 0.25;
    let brightness = max(col.r, max(col.g, col.b));
    let threshold = 1.05;
    let knee = 0.65;
    let soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    let contribution = max(soft * soft / (4.0 * knee + 1e-4), brightness - threshold) / max(brightness, 1e-4);
    return vec4<f32>(col.rgb * clamp(contribution, 0.0, 1.0), 1.0);
}

fn blur9(uv: vec2<f32>, direction: vec2<f32>) -> vec4<f32> {
    var weights = array<f32, 5>(0.227027, 0.1945946, 0.1216216, 0.054054, 0.016216);
    let texel = 1.0 / vec2<f32>(textureDimensions(src_tex));
    var sum = textureSampleLevel(src_tex, src_sampler, uv, 0.0) * weights[0];
    for (var i = 1; i < 5; i = i + 1) {
        let offset = direction * texel * f32(i) * 1.6;
        sum = sum
            + (textureSampleLevel(src_tex, src_sampler, uv + offset, 0.0)
                + textureSampleLevel(src_tex, src_sampler, uv - offset, 0.0)) * weights[i];
    }
    return sum;
}

@fragment
fn fs_blur_h(input: VsOut) -> @location(0) vec4<f32> {
    return blur9(input.uv, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_blur_v(input: VsOut) -> @location(0) vec4<f32> {
    return blur9(input.uv, vec2<f32>(0.0, 1.0));
}
