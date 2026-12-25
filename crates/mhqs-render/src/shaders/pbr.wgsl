// SPDX-License-Identifier: Apache-2.0
// Forward PBR shader: Cook-Torrance GGX metallic/roughness, normal mapping,
// ORM map, 2-cascade shadow map, directional + up to 4 point lights.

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

struct Material {
    base_color: vec4<f32>,
    // x: roughness scale, y: metallic scale, z: normal scale, w: emissive
    params: vec4<f32>,
};

struct Model {
    model: mat4x4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var shadow_tex: texture_depth_2d_array;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;

@group(1) @binding(0) var albedo_tex: texture_2d<f32>;
@group(1) @binding(1) var normal_tex: texture_2d<f32>;
@group(1) @binding(2) var orm_tex: texture_2d<f32>;
@group(1) @binding(3) var material_sampler: sampler;
@group(1) @binding(4) var<uniform> material: Material;

@group(2) @binding(0) var<uniform> model: Model;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) shadow_c0: vec4<f32>,
    @location(6) shadow_c1: vec4<f32>,
};

@vertex
fn vs_main(input: VsIn) -> VsOut {
    var out: VsOut;
    let world = model.model * vec4<f32>(input.position, 1.0);
    out.world_pos = world.xyz;
    let nm = mat3x3<f32>(model.model[0].xyz, model.model[1].xyz, model.model[2].xyz);
    out.world_normal = normalize(nm * input.normal);
    out.tangent = vec4<f32>(normalize(nm * input.tangent.xyz), input.tangent.w);
    out.uv = input.uv;
    out.color = input.color;
    out.clip = globals.view_proj * world;
    out.shadow_c0 = globals.shadow_cascade0 * world;
    out.shadow_c1 = globals.shadow_cascade1 * world;
    return out;
}

fn sample_shadow(clip: vec4<f32>, layer: i32, bias: f32) -> f32 {
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let depth = clamp(ndc.z - bias, 0.0, 1.0);
    if (globals.params2.y > 0.5) {
        let texel = 1.0 / max(globals.cascade_splits.z, 1.0);
        var sum = 0.0;
        for (var y = -1; y <= 1; y = y + 1) {
            for (var x = -1; x <= 1; x = x + 1) {
                sum = sum + textureSampleCompareLevel(
                    shadow_tex,
                    shadow_sampler,
                    uv + vec2<f32>(f32(x), f32(y)) * texel,
                    layer,
                    depth,
                );
            }
        }
        return sum / 9.0;
    }
    return textureSampleCompareLevel(shadow_tex, shadow_sampler, uv, layer, depth);
}

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (3.14159265 * d * d + 1e-6);
}

fn geometry_schlick_ggx(n_dot_x: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return n_dot_x / (n_dot_x * (1.0 - k) + k + 1e-6);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

fn evaluate_light(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    light_color: vec3<f32>,
    radiance: f32,
) -> vec3<f32> {
    let n_dot_l = max(dot(n, l), 0.0);
    if (n_dot_l <= 0.0 || radiance <= 0.0) {
        return vec3<f32>(0.0);
    }
    let h = normalize(v + l);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let h_dot_v = max(dot(h, v), 0.0);
    let ndf = distribution_ggx(n_dot_h, roughness);
    let g = geometry_schlick_ggx(n_dot_v, roughness) * geometry_schlick_ggx(n_dot_l, roughness);
    let f = fresnel_schlick(h_dot_v, f0);
    let specular = (ndf * g * f) / (4.0 * n_dot_v * n_dot_l + 1e-4);
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    let diffuse = kd * albedo / 3.14159265;
    return (diffuse + specular) * light_color * radiance * n_dot_l;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    let tex_albedo = textureSample(albedo_tex, material_sampler, input.uv);
    let orm = textureSample(orm_tex, material_sampler, input.uv);
    let normal_raw = textureSample(normal_tex, material_sampler, input.uv).xyz * 2.0 - 1.0;

    let albedo = tex_albedo.rgb * material.base_color.rgb * input.color.rgb;
    let n_geo = normalize(input.world_normal);
    let t = normalize(input.tangent.xyz - n_geo * dot(n_geo, input.tangent.xyz));
    let b = cross(n_geo, t) * input.tangent.w;
    let n_ts = vec3<f32>(normal_raw.xy * material.params.z, normal_raw.z);
    let n = normalize(t * n_ts.x + b * n_ts.y + n_geo * n_ts.z);

    let v = normalize(globals.camera_pos.xyz - input.world_pos);
    let roughness = clamp(orm.g * material.params.x, 0.04, 1.0);
    let metallic = clamp(orm.b * material.params.y, 0.0, 1.0);
    let ao = clamp(orm.r, 0.0, 1.0);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    let l = normalize(globals.light_dir.xyz);
    var shadow = 1.0;
    if (globals.params2.z > 0.5) {
        let view_depth = -(globals.view * vec4<f32>(input.world_pos, 1.0)).z;
        let bias = globals.cascade_splits.w * (1.0 + 2.0 * (1.0 - clamp(dot(n, l), 0.0, 1.0)));
        if (view_depth < globals.cascade_splits.x) {
            shadow = sample_shadow(input.shadow_c0, 0, bias);
        } else {
            shadow = sample_shadow(input.shadow_c1, 1, bias);
        }
    }

    var color = evaluate_light(
        n, v, l, albedo, metallic, roughness, f0,
        globals.light_color.rgb, globals.light_color.w * shadow,
    );

    let count = i32(globals.camera_forward.w + 0.5);
    for (var i = 0; i < 4; i = i + 1) {
        if (i >= count) {
            break;
        }
        let light_pos = globals.point_pos[i].xyz;
        let light_radius = max(globals.point_pos[i].w, 0.01);
        let to_light = light_pos - input.world_pos;
        let dist = length(to_light);
        let atten = pow(clamp(1.0 - dist / light_radius, 0.0, 1.0), 2.0) / (1.0 + dist * dist * 0.35);
        color = color + evaluate_light(
            n, v, to_light / max(dist, 1e-4), albedo, metallic, roughness, f0,
            globals.point_color[i].rgb, globals.point_color[i].w * atten,
        );
    }

    let hemi = mix(globals.ambient_ground.rgb, globals.ambient_sky.rgb, n.y * 0.5 + 0.5) * globals.ambient_sky.w;
    let diffuse_ambient = albedo * (1.0 - metallic) * hemi * ao;
    let spec_ambient = f0 * globals.ambient_sky.rgb * globals.ambient_sky.w * (1.0 - roughness) * 0.55 * ao;
    color = color + diffuse_ambient + spec_ambient;
    color = color + albedo * material.params.w;

    return vec4<f32>(color, 1.0);
}
