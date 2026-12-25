// SPDX-License-Identifier: Apache-2.0
//! Offscreen rendering smoke test. Skips gracefully when no graphics adapter
//! is available (e.g. GPU-less CI), but exercises the full pipeline on any
//! software or hardware Vulkan/GL adapter.

use glam::{Mat4, Vec3};
use mhqs_asset::{generate_pbr_set, SurfaceKind};
use mhqs_render::{
    Camera, DrawCall, FrameScene, MaterialTextures, MeshData, QualitySettings, Renderer,
    RendererConfig, UiDrawList,
};

fn try_renderer(width: u32, height: u32) -> Option<Renderer> {
    match Renderer::new_headless(RendererConfig {
        width,
        height,
        shadow_resolution: 512,
        ..Default::default()
    }) {
        Ok(renderer) => Some(renderer),
        Err(err) => {
            eprintln!("skipping GPU smoke test: {err}");
            None
        }
    }
}

#[test]
fn headless_render_produces_non_blank_image_and_quality_toggles() {
    let Some(mut renderer) = try_renderer(640, 360) else {
        return;
    };
    eprintln!(
        "renderer adapter: {} ({:?})",
        renderer.adapter_name(),
        renderer.backend()
    );

    let wood = generate_pbr_set(SurfaceKind::Wood, 64, 42);
    let brick = generate_pbr_set(SurfaceKind::Brick, 64, 42);
    let metal = generate_pbr_set(SurfaceKind::Metal, 64, 42);
    let wood_mat = renderer.create_material(&MaterialTextures {
        albedo: wood.albedo,
        normal: wood.normal,
        orm: wood.orm,
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness_scale: 1.0,
        metallic_scale: 1.0,
        normal_scale: 1.0,
        emissive: 0.0,
    });
    let brick_mat = renderer.create_material(&MaterialTextures {
        albedo: brick.albedo,
        normal: brick.normal,
        orm: brick.orm,
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness_scale: 1.0,
        metallic_scale: 1.0,
        normal_scale: 1.0,
        emissive: 0.0,
    });
    let metal_mat = renderer.create_material(&MaterialTextures {
        albedo: metal.albedo,
        normal: metal.normal,
        orm: metal.orm,
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness_scale: 1.0,
        metallic_scale: 1.0,
        normal_scale: 1.0,
        emissive: 0.0,
    });

    let floor = renderer.create_mesh(&MeshData::floor_rect(
        -6.0, -6.0, 6.0, 6.0, 0.0, 0.5, [1.0; 4],
    ));
    let wall = renderer.create_mesh(&MeshData::wall(
        Vec3::new(-4.0, 0.0, -3.0),
        Vec3::new(4.0, 0.0, -3.0),
        3.0,
        0.5,
        [1.0; 4],
    ));
    let cube = renderer.create_mesh(&MeshData::box_mesh(Vec3::new(1.2, 1.2, 1.2), 1.0, [1.0; 4]));
    let metal_cube =
        renderer.create_mesh(&MeshData::box_mesh(Vec3::new(0.9, 0.9, 0.9), 1.0, [1.0; 4]));

    let camera = Camera::perspective(
        Vec3::new(4.5, 3.2, 5.5),
        Vec3::new(0.0, 0.9, 0.0),
        55.0,
        640.0 / 360.0,
        0.1,
        60.0,
    );
    let mut frame = FrameScene::new(camera);
    frame.quality = QualitySettings::medium();
    frame.draws = vec![
        DrawCall {
            mesh: floor,
            material: wood_mat,
            transform: Mat4::IDENTITY,
            cast_shadow: false,
        },
        DrawCall {
            mesh: wall,
            material: brick_mat,
            transform: Mat4::IDENTITY,
            cast_shadow: false,
        },
        DrawCall {
            mesh: cube,
            material: wood_mat,
            transform: Mat4::from_translation(Vec3::new(-0.8, 0.6, 0.0)),
            cast_shadow: true,
        },
        DrawCall {
            mesh: metal_cube,
            material: metal_mat,
            transform: Mat4::from_translation(Vec3::new(1.1, 0.45, -0.4)),
            cast_shadow: true,
        },
    ];
    frame.point_lights.push(mhqs_render::PointLight {
        position: Vec3::new(2.0, 2.2, 2.0),
        color: Vec3::new(1.0, 0.55, 0.25),
        intensity: 6.0,
        radius: 7.0,
    });

    let mut ui = UiDrawList::new();
    ui.atlas_size = [2.0, 2.0];
    ui.rect(12.0, 12.0, 120.0, 24.0, [0.1, 0.1, 0.1, 0.8]);
    frame.ui = ui;

    renderer.render(&frame).expect("render with medium quality");
    let rgba = renderer.capture_rgba8().expect("capture pixels");
    assert_eq!(rgba.len(), 640 * 360 * 4);
    let (mean, variance, min_luma, max_luma) = analyze(&rgba);
    eprintln!("medium quality: mean={mean:.1} variance={variance:.1} luma={min_luma}..{max_luma}");
    assert!(variance > 50.0, "image looks flat: variance={variance}");
    assert!(max_luma > 80, "image is too dark: max luma {max_luma}");
    assert!(min_luma < max_luma, "image has no contrast");

    // Save a debug screenshot for visual inspection outside the test harness.
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.screenshots/render_smoke_medium.png");
    renderer.save_png(&out).expect("save png");
    eprintln!("wrote {}", out.display());

    // Quality tiers must visibly differ (low disables shadows/ssao/bloom/motion blur).
    frame.quality = QualitySettings::low();
    renderer.render(&frame).expect("render low");
    let low = renderer.capture_rgba8().expect("capture low");
    assert_ne!(low, rgba, "low quality output should differ from medium");

    // Moving the camera a little exercises motion blur / reprojection paths.
    frame.quality = QualitySettings::high();
    frame.camera.eye += Vec3::new(0.3, 0.0, 0.2);
    renderer.render(&frame).expect("render high moving");
    let high = renderer.capture_rgba8().expect("capture high");
    let (_, high_var, _, _) = analyze(&high);
    assert!(high_var > 50.0);

    // Orthographic top-down camera path.
    frame.quality = QualitySettings::medium();
    frame.camera = Camera::orthographic(
        Vec3::new(0.0, 20.0, 0.0),
        Vec3::ZERO,
        Vec3::NEG_Z,
        6.0,
        640.0 / 360.0,
        0.1,
        60.0,
    );
    renderer.render(&frame).expect("render top-down");
    let top = renderer.capture_rgba8().expect("capture top-down");
    let (_, top_var, _, top_max) = analyze(&top);
    eprintln!("top-down: variance={top_var:.1} max_luma={top_max}");
    assert!(top_var > 30.0 && top_max > 40);
    let out_top = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.screenshots/render_smoke_topdown.png");
    renderer.save_png(&out_top).expect("save topdown png");
}

fn analyze(rgba: &[u8]) -> (f32, f32, u8, u8) {
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut min_luma = 255u8;
    let mut max_luma = 0u8;
    let count = (rgba.len() / 4) as f64;
    for px in rgba.chunks_exact(4) {
        let luma = (0.299 * px[0] as f64 + 0.587 * px[1] as f64 + 0.114 * px[2] as f64) as u8;
        min_luma = min_luma.min(luma);
        max_luma = max_luma.max(luma);
        sum += luma as f64;
        sum_sq += (luma as f64) * (luma as f64);
    }
    let mean = sum / count;
    let variance = (sum_sq / count) - mean * mean;
    (mean as f32, variance as f32, min_luma, max_luma)
}
