// SPDX-License-Identifier: Apache-2.0
//! wgpu renderer: offscreen or swapchain output, forward PBR, cascaded shadow
//! maps, bloom, post-processing, UI overlay and screenshot capture.

use std::borrow::Cow;
use std::num::NonZeroU64;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use mhqs_asset::{decode_ktx2, AssetError, TextureData};
use thiserror::Error;
use wgpu::util::DeviceExt;

use crate::camera::Camera;
use crate::mesh::{MeshData, Vertex};
use crate::quality::QualitySettings;
use crate::ui::UiDrawList;

pub const MAX_POINT_LIGHTS: usize = 4;
const SHADOW_CASCADES: usize = 2;
/// Dynamic uniform offset alignment (wgpu default minimum is 256 bytes).
const MODEL_STRIDE: u64 = 256;
const MODEL_UNIFORM_SIZE: u64 = 80; // mat4 + vec4

const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

const PBR_SHADER: &str = include_str!("shaders/pbr.wgsl");
const SHADOW_SHADER: &str = include_str!("shaders/shadow.wgsl");
const BLOOM_SHADER: &str = include_str!("shaders/bloom.wgsl");
const POST_SHADER: &str = include_str!("shaders/post.wgsl");
const BLIT_SHADER: &str = include_str!("shaders/blit.wgsl");
const UI_SHADER: &str = include_str!("shaders/ui.wgsl");

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no suitable graphics adapter found: {0}")]
    Adapter(String),
    #[error("failed to create wgpu device: {0}")]
    Device(String),
    #[error("failed to create surface: {0}")]
    Surface(String),
    #[error("asset error: {0}")]
    Asset(#[from] AssetError),
    #[error("invalid handle: {0}")]
    InvalidHandle(String),
    #[error("screenshot capture failed: {0}")]
    Capture(String),
    #[error("failed to write image `{path}`: {message}")]
    Image { path: String, message: String },
    #[error("invalid UI atlas: {0}")]
    UiAtlas(String),
}

/// Renderer creation options (sizes and GPU backend selection).
#[derive(Debug, Clone)]
pub struct RendererConfig {
    pub width: u32,
    pub height: u32,
    pub shadow_resolution: u32,
    pub backends: wgpu::Backends,
    pub present_mode: wgpu::PresentMode,
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            shadow_resolution: 1024,
            backends: wgpu::Backends::all(),
            present_mode: wgpu::PresentMode::AutoVsync,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Globals {
    view: Mat4,
    proj: Mat4,
    view_proj: Mat4,
    inv_view_proj: Mat4,
    prev_view_proj: Mat4,
    camera_pos: Vec4,
    camera_forward: Vec4,
    light_dir: Vec4,
    light_color: Vec4,
    ambient_sky: Vec4,
    ambient_ground: Vec4,
    shadow_cascade0: Mat4,
    shadow_cascade1: Mat4,
    cascade_splits: Vec4,
    viewport: Vec4,
    near_far: Vec4,
    params: Vec4,
    params2: Vec4,
    point_pos: [Vec4; MAX_POINT_LIGHTS],
    point_color: [Vec4; MAX_POINT_LIGHTS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ModelUniform {
    model: Mat4,
    params: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

/// Directional sun light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    /// Unit vector pointing from the scene toward the light.
    pub direction: Vec3,
    pub color: Vec3,
    pub intensity: f32,
}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self {
            direction: Vec3::new(0.42, 0.82, 0.38).normalize(),
            color: Vec3::new(1.0, 0.90, 0.76),
            intensity: 2.7,
        }
    }
}

/// Local point light (lanterns, stove glow, ...).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointLight {
    pub position: Vec3,
    pub color: Vec3,
    pub intensity: f32,
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MeshHandle(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MaterialHandle(pub usize);

/// One mesh instance in the frame.
#[derive(Debug, Clone)]
pub struct DrawCall {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
    pub transform: Mat4,
    pub cast_shadow: bool,
}

/// Everything the renderer needs for one frame.
#[derive(Debug, Clone)]
pub struct FrameScene {
    pub camera: Camera,
    pub quality: QualitySettings,
    pub directional: DirectionalLight,
    pub ambient_sky: Vec3,
    pub ambient_ground: Vec3,
    pub ambient_intensity: f32,
    pub point_lights: Vec<PointLight>,
    pub draws: Vec<DrawCall>,
    pub ui: UiDrawList,
    pub exposure: f32,
    pub fog_density: f32,
    pub time_s: f32,
}

impl FrameScene {
    pub fn new(camera: Camera) -> Self {
        Self {
            camera,
            quality: QualitySettings::medium(),
            directional: DirectionalLight::default(),
            ambient_sky: Vec3::new(0.30, 0.38, 0.55),
            ambient_ground: Vec3::new(0.16, 0.12, 0.09),
            ambient_intensity: 0.9,
            point_lights: Vec::new(),
            draws: Vec::new(),
            ui: UiDrawList::new(),
            exposure: 1.0,
            fog_density: 0.012,
            time_s: 0.0,
        }
    }
}

/// CPU-side material description.
#[derive(Debug, Clone)]
pub struct MaterialTextures {
    pub albedo: TextureData,
    pub normal: TextureData,
    pub orm: TextureData,
    pub base_color: [f32; 4],
    pub roughness_scale: f32,
    pub metallic_scale: f32,
    pub normal_scale: f32,
    pub emissive: f32,
}

impl MaterialTextures {
    /// Decode three KTX2 containers and build a material description.
    #[allow(clippy::too_many_arguments)]
    pub fn from_ktx2(
        albedo_ktx2: &[u8],
        normal_ktx2: &[u8],
        orm_ktx2: &[u8],
        base_color: [f32; 4],
        roughness_scale: f32,
        metallic_scale: f32,
        normal_scale: f32,
        emissive: f32,
    ) -> Result<Self, RenderError> {
        Ok(Self {
            albedo: decode_ktx2(albedo_ktx2)?,
            normal: decode_ktx2(normal_ktx2)?,
            orm: decode_ktx2(orm_ktx2)?,
            base_color,
            roughness_scale,
            metallic_scale,
            normal_scale,
            emissive,
        })
    }
}

struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    vertex_capacity: u64,
    index_capacity: u64,
}

struct GpuMaterial {
    bind_group: wgpu::BindGroup,
    _uniform: wgpu::Buffer,
    _textures: Vec<wgpu::Texture>,
}

struct SurfaceState {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

struct Targets {
    _shadow_view: wgpu::TextureView,
    shadow_layer_views: [wgpu::TextureView; SHADOW_CASCADES],
    hdr_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    ldr_texture: wgpu::Texture,
    ldr_view: wgpu::TextureView,
    bloom_bright_view: wgpu::TextureView,
    bloom_a_view: wgpu::TextureView,
    bloom_b_view: wgpu::TextureView,
    globals_bind_group: wgpu::BindGroup,
    globals_only_bind_group: wgpu::BindGroup,
    post_bind_group: wgpu::BindGroup,
    bloom_groups: [wgpu::BindGroup; 3],
    blit_bind_group: wgpu::BindGroup,
}

/// The GPU renderer. Works both with an offscreen target (headless) and a
/// window swapchain.
pub struct Renderer {
    _instance: wgpu::Instance,
    adapter_info: wgpu::AdapterInfo,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Option<SurfaceState>,
    config: RendererConfig,
    width: u32,
    height: u32,
    // Layouts
    globals_layout: wgpu::BindGroupLayout,
    globals_only_layout: wgpu::BindGroupLayout,
    model_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    post_layout: wgpu::BindGroupLayout,
    bloom_layout: wgpu::BindGroupLayout,
    blit_layout: wgpu::BindGroupLayout,
    ui_layout: wgpu::BindGroupLayout,
    // Pipelines
    shadow_pipeline: wgpu::RenderPipeline,
    pbr_pipeline: wgpu::RenderPipeline,
    bloom_bright_pipeline: wgpu::RenderPipeline,
    bloom_blur_h_pipeline: wgpu::RenderPipeline,
    bloom_blur_v_pipeline: wgpu::RenderPipeline,
    post_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    ui_pipeline: wgpu::RenderPipeline,
    // Samplers
    material_sampler: wgpu::Sampler,
    shadow_sampler: wgpu::Sampler,
    post_sampler: wgpu::Sampler,
    // Buffers and resources
    globals_buffer: wgpu::Buffer,
    model_buffer: wgpu::Buffer,
    model_bind_group: wgpu::BindGroup,
    model_capacity: usize,
    meshes: Vec<GpuMesh>,
    materials: Vec<GpuMaterial>,
    targets: Targets,
    ui_atlas_view: wgpu::TextureView,
    ui_bind_group: wgpu::BindGroup,
    ui_atlas_size: [f32; 2],
    ui_vertex_buffer: wgpu::Buffer,
    ui_vertex_capacity: usize,
    last_view_proj: Option<Mat4>,
    frame_counter: u64,
}

fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x4,
        3 => Float32x2,
        4 => Float32x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

fn ui_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<UiVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    sample_type: wgpu::TextureSampleType,
    dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    comparison: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(if comparison {
            wgpu::SamplerBindingType::Comparison
        } else {
            wgpu::SamplerBindingType::Filtering
        }),
        count: None,
    }
}

fn create_shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
    })
}

#[allow(clippy::too_many_arguments)]
fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vs_entry: &str,
    fs_entry: Option<&str>,
    target_format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    depth_format: Option<wgpu::TextureFormat>,
    depth_write: bool,
    bias: wgpu::DepthBiasState,
    vertex_buffers: &[wgpu::VertexBufferLayout<'_>],
) -> wgpu::RenderPipeline {
    let targets: Vec<Option<wgpu::ColorTargetState>> = match fs_entry {
        Some(_) => vec![Some(wgpu::ColorTargetState {
            format: target_format,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        })],
        None => Vec::new(),
    };
    let fragment = fs_entry.map(|entry| wgpu::FragmentState {
        module: shader,
        entry_point: entry,
        compilation_options: Default::default(),
        targets: &targets,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vs_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: vs_entry,
            compilation_options: Default::default(),
            buffers: vertex_buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: depth_format.map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: depth_write,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias,
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment,
        multiview: None,
    })
}

/// Fit an orthographic light projection around a camera frustum slice.
fn fit_cascade(camera: &Camera, light_dir: Vec3, near: f32, far: f32, resolution: u32) -> Mat4 {
    let corners = camera.frustum_slice_corners(near, far);
    let mut center = Vec3::ZERO;
    for c in corners {
        center += c;
    }
    center /= 8.0;
    let light_dir = light_dir.normalize_or_zero();
    let up = if light_dir.y.abs() > 0.95 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let eye = center + light_dir * (far + 10.0);
    let light_view = Mat4::look_at_rh(eye, center, up);
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for c in corners {
        let p = light_view.transform_point3(c);
        min = min.min(p);
        max = max.max(p);
    }
    // Snap extents to texel size to reduce shadow shimmer.
    let res = resolution.max(64) as f32;
    let texel_x = (max.x - min.x) / res;
    let texel_y = (max.y - min.y) / res;
    let mut min_x = (min.x / texel_x).floor() * texel_x;
    let mut min_y = (min.y / texel_y).floor() * texel_y;
    let width = ((max.x - min.x) / texel_x).ceil() * texel_x;
    let height = ((max.y - min.y) / texel_y).ceil() * texel_y;
    min_x = min_x.min(max.x - width).max(min.x - texel_x);
    min_y = min_y.min(max.y - height).max(min.y - texel_y);
    let near_plane = (-max.z - 0.5).max(0.01);
    let far_plane = (-min.z + 0.5).max(near_plane + 0.1);
    let proj = Mat4::orthographic_rh(
        min_x,
        min_x + width,
        min_y,
        min_y + height,
        near_plane,
        far_plane,
    );
    proj * light_view
}

impl Renderer {
    /// Create an offscreen renderer (no window or swapchain).
    pub fn new_headless(config: RendererConfig) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: config.backends,
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            tracing::warn!("primary adapter unavailable; retrying with fallback adapter");
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| RenderError::Adapter("no suitable adapter found".into()))?;
        Self::finish_new(instance, adapter, None, config)
    }

    /// Create a renderer bound to a window swapchain. `window` must implement
    /// wgpu's window handle traits (winit windows do via a thin wrapper).
    pub fn new_windowed<W: wgpu::WindowHandle + 'static>(
        window: W,
        config: RendererConfig,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: config.backends,
            ..Default::default()
        });
        let surface = instance
            .create_surface(window)
            .map_err(|err| RenderError::Surface(err.to_string()))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| RenderError::Adapter("no surface-compatible adapter found".into()))?;
        Self::finish_new(instance, adapter, Some(surface), config)
    }

    fn finish_new(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        surface: Option<wgpu::Surface<'static>>,
        config: RendererConfig,
    ) -> Result<Self, RenderError> {
        let adapter_info = adapter.get_info();
        tracing::info!(
            adapter = %adapter_info.name,
            backend = ?adapter_info.backend,
            "initializing renderer"
        );
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("mhqs-device"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
            },
            None,
        ))
        .map_err(|err| RenderError::Device(err.to_string()))?;

        let width = config.width.max(16);
        let height = config.height.max(16);

        let surface_state = match surface {
            Some(surface) => {
                let caps = surface.get_capabilities(&adapter);
                let format = caps
                    .formats
                    .iter()
                    .copied()
                    .find(|f| f.is_srgb())
                    .unwrap_or(caps.formats[0]);
                let surface_config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width,
                    height,
                    present_mode: config.present_mode,
                    alpha_mode: caps.alpha_modes[0],
                    view_formats: Vec::new(),
                    desired_maximum_frame_latency: 2,
                };
                surface.configure(&device, &surface_config);
                Some(SurfaceState {
                    surface,
                    config: surface_config,
                })
            }
            None => None,
        };
        let surface_format = surface_state
            .as_ref()
            .map(|s| s.config.format)
            .unwrap_or(LDR_FORMAT);

        // --- Bind group layouts ---
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, false),
                texture_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Depth,
                    wgpu::TextureViewDimension::D2Array,
                ),
                sampler_entry(2, wgpu::ShaderStages::FRAGMENT, true),
            ],
        });
        let globals_only_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals-only-layout"),
                entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, false)],
            });
        let model_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("model-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(MODEL_UNIFORM_SIZE),
                },
                count: None,
            }],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material-layout"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(3, wgpu::ShaderStages::FRAGMENT, false),
                uniform_entry(4, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false),
                texture_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Depth,
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(
                    3,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(4, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let bloom_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom-layout"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(1, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit-layout"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(1, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let ui_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui-layout"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(1, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });

        // --- Shaders ---
        let pbr_shader = create_shader(&device, "pbr.wgsl", PBR_SHADER);
        let shadow_shader = create_shader(&device, "shadow.wgsl", SHADOW_SHADER);
        let bloom_shader = create_shader(&device, "bloom.wgsl", BLOOM_SHADER);
        let post_shader = create_shader(&device, "post.wgsl", POST_SHADER);
        let blit_shader = create_shader(&device, "blit.wgsl", BLIT_SHADER);
        let ui_shader = create_shader(&device, "ui.wgsl", UI_SHADER);

        // --- Pipeline layouts ---
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow-pl"),
            bind_group_layouts: &[&globals_only_layout, &model_layout],
            push_constant_ranges: &[],
        });
        let pbr_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pbr-pl"),
            bind_group_layouts: &[&globals_layout, &material_layout, &model_layout],
            push_constant_ranges: &[],
        });
        let bloom_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bloom-pl"),
            bind_group_layouts: &[&bloom_layout],
            push_constant_ranges: &[],
        });
        let post_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post-pl"),
            bind_group_layouts: &[&post_layout],
            push_constant_ranges: &[],
        });
        let blit_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blit-pl"),
            bind_group_layouts: &[&blit_layout],
            push_constant_ranges: &[],
        });
        let ui_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui-pl"),
            bind_group_layouts: &[&globals_only_layout, &ui_layout],
            push_constant_ranges: &[],
        });

        let vb = [vertex_buffer_layout()];
        let empty_vb: [wgpu::VertexBufferLayout<'_>; 0] = [];
        let ui_vb = [ui_vertex_buffer_layout()];

        let shadow_pipeline = create_pipeline(
            &device,
            &shadow_layout,
            &shadow_shader,
            "vs_main",
            None,
            LDR_FORMAT,
            None,
            Some(SHADOW_FORMAT),
            true,
            wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
            &vb,
        );
        let pbr_pipeline = create_pipeline(
            &device,
            &pbr_layout,
            &pbr_shader,
            "vs_main",
            Some("fs_main"),
            HDR_FORMAT,
            None,
            Some(SHADOW_FORMAT),
            true,
            wgpu::DepthBiasState::default(),
            &vb,
        );
        let bloom_bright_pipeline = create_pipeline(
            &device,
            &bloom_pl,
            &bloom_shader,
            "vs_fullscreen",
            Some("fs_bright"),
            HDR_FORMAT,
            None,
            None,
            false,
            wgpu::DepthBiasState::default(),
            &empty_vb,
        );
        let bloom_blur_h_pipeline = create_pipeline(
            &device,
            &bloom_pl,
            &bloom_shader,
            "vs_fullscreen",
            Some("fs_blur_h"),
            HDR_FORMAT,
            None,
            None,
            false,
            wgpu::DepthBiasState::default(),
            &empty_vb,
        );
        let bloom_blur_v_pipeline = create_pipeline(
            &device,
            &bloom_pl,
            &bloom_shader,
            "vs_fullscreen",
            Some("fs_blur_v"),
            HDR_FORMAT,
            None,
            None,
            false,
            wgpu::DepthBiasState::default(),
            &empty_vb,
        );
        let post_pipeline = create_pipeline(
            &device,
            &post_pl,
            &post_shader,
            "vs_fullscreen",
            Some("fs_main"),
            LDR_FORMAT,
            None,
            None,
            false,
            wgpu::DepthBiasState::default(),
            &empty_vb,
        );
        let blit_pipeline = create_pipeline(
            &device,
            &blit_pl,
            &blit_shader,
            "vs_fullscreen",
            Some("fs_main"),
            surface_format,
            None,
            None,
            false,
            wgpu::DepthBiasState::default(),
            &empty_vb,
        );
        let ui_pipeline = create_pipeline(
            &device,
            &ui_pl,
            &ui_shader,
            "vs_main",
            Some("fs_main"),
            LDR_FORMAT,
            Some(wgpu::BlendState::ALPHA_BLENDING),
            None,
            false,
            wgpu::DepthBiasState::default(),
            &ui_vb,
        );

        // --- Samplers ---
        let material_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let post_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // --- Uniform buffers ---
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let model_capacity = 1024usize;
        let model_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model-uniforms"),
            size: MODEL_STRIDE * model_capacity as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let model_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model-bg"),
            layout: &model_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &model_buffer,
                    offset: 0,
                    size: NonZeroU64::new(MODEL_UNIFORM_SIZE),
                }),
            }],
        });

        // Default white 2x2 UI atlas.
        let default_atlas: Vec<u8> = vec![255u8; 2 * 2 * 4];
        let ui_atlas_texture = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("ui-atlas-default"),
                size: wgpu::Extent3d {
                    width: 2,
                    height: 2,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &default_atlas,
        );
        let ui_atlas_view = ui_atlas_texture.create_view(&Default::default());
        let ui_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui-bg"),
            layout: &ui_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&ui_atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&post_sampler),
                },
            ],
        });
        let ui_vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui-vertices"),
            size: (ui_vertex_capacity_initial()) as u64 * std::mem::size_of::<UiVertex>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let targets = Self::create_targets(
            &device,
            &globals_layout,
            &globals_only_layout,
            &post_layout,
            &bloom_layout,
            &blit_layout,
            &globals_buffer,
            &shadow_sampler,
            &post_sampler,
            width,
            height,
            config.shadow_resolution,
        );

        Ok(Self {
            _instance: instance,
            adapter_info,
            device,
            queue,
            surface: surface_state,
            config,
            width,
            height,
            globals_layout,
            globals_only_layout,
            model_layout,
            material_layout,
            post_layout,
            bloom_layout,
            blit_layout,
            ui_layout,
            shadow_pipeline,
            pbr_pipeline,
            bloom_bright_pipeline,
            bloom_blur_h_pipeline,
            bloom_blur_v_pipeline,
            post_pipeline,
            blit_pipeline,
            ui_pipeline,
            material_sampler,
            shadow_sampler,
            post_sampler,
            globals_buffer,
            model_buffer,
            model_bind_group,
            model_capacity,
            meshes: Vec::new(),
            materials: Vec::new(),
            targets,
            ui_atlas_view,
            ui_bind_group,
            ui_atlas_size: [2.0, 2.0],
            ui_vertex_buffer,
            ui_vertex_capacity: ui_vertex_capacity_initial(),
            last_view_proj: None,
            frame_counter: 0,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_targets(
        device: &wgpu::Device,
        globals_layout: &wgpu::BindGroupLayout,
        globals_only_layout: &wgpu::BindGroupLayout,
        post_layout: &wgpu::BindGroupLayout,
        bloom_layout: &wgpu::BindGroupLayout,
        blit_layout: &wgpu::BindGroupLayout,
        globals_buffer: &wgpu::Buffer,
        shadow_sampler: &wgpu::Sampler,
        post_sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        shadow_res: u32,
    ) -> Targets {
        let shadow_res = shadow_res.clamp(256, 4096);
        let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow-map"),
            size: wgpu::Extent3d {
                width: shadow_res,
                height: shadow_res,
                depth_or_array_layers: SHADOW_CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layer_view = |layer: u32| {
            shadow_tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let shadow_layer_views = [layer_view(0), layer_view(1)];

        let hdr_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let hdr_view = hdr_tex.create_view(&Default::default());

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());

        let ldr_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ldr-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: LDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let ldr_view = ldr_texture.create_view(&Default::default());

        let bloom_w = (width / 4).max(1);
        let bloom_h = (height / 4).max(1);
        let make_bloom = |label: &str| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: bloom_w,
                    height: bloom_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            tex.create_view(&Default::default())
        };
        let bloom_bright_view = make_bloom("bloom-bright");
        let bloom_a_view = make_bloom("bloom-a");
        let bloom_b_view = make_bloom("bloom-b");

        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals-bg"),
            layout: globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(shadow_sampler),
                },
            ],
        });
        let globals_only_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals-only-bg"),
            layout: globals_only_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buffer.as_entire_binding(),
            }],
        });
        let post_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post-bg"),
            layout: post_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&hdr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&bloom_b_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(post_sampler),
                },
            ],
        });
        let bloom_group = |label: &str, view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: bloom_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(post_sampler),
                    },
                ],
            })
        };
        let bloom_groups = [
            bloom_group("bloom-bright-bg", &hdr_view),
            bloom_group("bloom-h-bg", &bloom_bright_view),
            bloom_group("bloom-v-bg", &bloom_a_view),
        ];
        let blit_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit-bg"),
            layout: blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&ldr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(post_sampler),
                },
            ],
        });

        Targets {
            _shadow_view: shadow_view,
            shadow_layer_views,
            hdr_view,
            depth_view,
            ldr_texture,
            ldr_view,
            bloom_bright_view,
            bloom_a_view,
            bloom_b_view,
            globals_bind_group,
            globals_only_bind_group,
            post_bind_group,
            bloom_groups,
            blit_bind_group,
        }
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_info.name
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.adapter_info.backend
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn frame_count(&self) -> u64 {
        self.frame_counter
    }

    /// Resize render targets (and the swapchain when windowed).
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(16);
        let height = height.max(16);
        if width == self.width && height == self.height {
            return;
        }
        self.width = width;
        self.height = height;
        if let Some(state) = self.surface.as_mut() {
            state.config.width = width;
            state.config.height = height;
            state.surface.configure(&self.device, &state.config);
        }
        self.targets = Self::create_targets(
            &self.device,
            &self.globals_layout,
            &self.globals_only_layout,
            &self.post_layout,
            &self.bloom_layout,
            &self.blit_layout,
            &self.globals_buffer,
            &self.shadow_sampler,
            &self.post_sampler,
            width,
            height,
            self.config.shadow_resolution,
        );
    }

    /// Upload a newly generated UI font atlas.
    pub fn set_ui_atlas(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), RenderError> {
        if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
            return Err(RenderError::UiAtlas(format!(
                "expected {width}x{height}x4 bytes, got {}",
                rgba.len()
            )));
        }
        let texture = self.device.create_texture_with_data(
            &self.queue,
            &wgpu::TextureDescriptor {
                label: Some("ui-atlas"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            rgba,
        );
        let view = texture.create_view(&Default::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui-bg"),
            layout: &self.ui_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.post_sampler),
                },
            ],
        });
        self.ui_atlas_view = view;
        self.ui_bind_group = bind_group;
        self.ui_atlas_size = [width as f32, height as f32];
        Ok(())
    }

    /// Create a mesh on the GPU.
    pub fn create_mesh(&mut self, data: &MeshData) -> MeshHandle {
        let handle = MeshHandle(self.meshes.len());
        let vertex_capacity = (data.vertices.len().max(1) * 2).next_power_of_two() as u64;
        let index_capacity = (data.indices.len().max(3) * 2).next_power_of_two() as u64;
        let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh-vb"),
            size: vertex_capacity * std::mem::size_of::<Vertex>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh-ib"),
            size: index_capacity * std::mem::size_of::<u32>() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !data.vertices.is_empty() {
            self.queue
                .write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&data.vertices));
        }
        if !data.indices.is_empty() {
            self.queue
                .write_buffer(&index_buffer, 0, bytemuck::cast_slice(&data.indices));
        }
        self.meshes.push(GpuMesh {
            vertex_buffer,
            index_buffer,
            index_count: data.indices.len() as u32,
            vertex_capacity,
            index_capacity,
        });
        handle
    }

    /// Replace mesh geometry (e.g. CPU-skinned character), growing buffers if needed.
    pub fn update_mesh(&mut self, handle: MeshHandle, data: &MeshData) -> Result<(), RenderError> {
        let mesh = self
            .meshes
            .get_mut(handle.0)
            .ok_or_else(|| RenderError::InvalidHandle(format!("mesh {}", handle.0)))?;
        let vertex_count = data.vertices.len().max(1) as u64;
        let index_count = data.indices.len().max(3) as u64;
        if vertex_count > mesh.vertex_capacity {
            mesh.vertex_capacity = vertex_count.next_power_of_two();
            mesh.vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh-vb"),
                size: mesh.vertex_capacity * std::mem::size_of::<Vertex>() as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if index_count > mesh.index_capacity {
            mesh.index_capacity = index_count.next_power_of_two();
            mesh.index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh-ib"),
                size: mesh.index_capacity * std::mem::size_of::<u32>() as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !data.vertices.is_empty() {
            self.queue
                .write_buffer(&mesh.vertex_buffer, 0, bytemuck::cast_slice(&data.vertices));
        }
        if !data.indices.is_empty() {
            self.queue
                .write_buffer(&mesh.index_buffer, 0, bytemuck::cast_slice(&data.indices));
        }
        mesh.index_count = data.indices.len() as u32;
        Ok(())
    }

    fn upload_texture(&self, data: &TextureData, label: &str) -> wgpu::Texture {
        let format = if data.srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: data.width,
                height: data.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: data.level_count(),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, bytes) in data.levels.iter().enumerate() {
            let (w, h) = data.mip_dimensions(level);
            self.queue.write_texture(
                wgpu::ImageCopyTexture {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        texture
    }

    /// Upload a material from decoded textures.
    pub fn create_material(&mut self, desc: &MaterialTextures) -> MaterialHandle {
        let albedo = self.upload_texture(&desc.albedo, "material-albedo");
        let normal = self.upload_texture(&desc.normal, "material-normal");
        let orm = self.upload_texture(&desc.orm, "material-orm");
        let albedo_view = albedo.create_view(&Default::default());
        let normal_view = normal.create_view(&Default::default());
        let orm_view = orm.create_view(&Default::default());
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("material-uniform"),
                contents: bytemuck::bytes_of(&MaterialUniform {
                    base_color: desc.base_color,
                    params: [
                        desc.roughness_scale,
                        desc.metallic_scale,
                        desc.normal_scale,
                        desc.emissive,
                    ],
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material-bg"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&orm_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.material_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        self.materials.push(GpuMaterial {
            bind_group,
            _uniform: uniform,
            _textures: vec![albedo, normal, orm],
        });
        MaterialHandle(self.materials.len() - 1)
    }

    fn ensure_model_capacity(&mut self, required: usize) {
        if required <= self.model_capacity {
            return;
        }
        let new_capacity = required.next_power_of_two();
        self.model_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("model-uniforms"),
            size: MODEL_STRIDE * new_capacity as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.model_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model-bg"),
            layout: &self.model_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.model_buffer,
                    offset: 0,
                    size: NonZeroU64::new(MODEL_UNIFORM_SIZE),
                }),
            }],
        });
        self.model_capacity = new_capacity;
    }

    /// Render one frame to the offscreen LDR target (and present if windowed).
    pub fn render(&mut self, frame: &FrameScene) -> Result<(), RenderError> {
        let quality = frame.quality.sanitized();
        let camera = &frame.camera;

        // Validate handles first.
        for draw in &frame.draws {
            if draw.mesh.0 >= self.meshes.len() {
                return Err(RenderError::InvalidHandle(format!("mesh {}", draw.mesh.0)));
            }
            if draw.material.0 >= self.materials.len() {
                return Err(RenderError::InvalidHandle(format!(
                    "material {}",
                    draw.material.0
                )));
            }
        }

        // Globals + cascade fitting.
        let view = camera.view_matrix();
        let proj = camera.projection_matrix();
        let view_proj = proj * view;
        let prev_view_proj = self.last_view_proj.unwrap_or(view_proj);
        let light_dir = frame.directional.direction.normalize_or_zero();
        let cascades = quality.shadow_cascades.clamp(1, 2);
        let split0 = if cascades >= 2 {
            camera.near + (camera.far - camera.near) * 0.22
        } else {
            camera.far * 2.0
        };
        let shadow_res = self.config.shadow_resolution.clamp(256, 4096);
        let c0 = fit_cascade(camera, light_dir, camera.near.max(0.05), split0, shadow_res);
        let c1 = fit_cascade(
            camera,
            light_dir,
            split0.max(camera.near + 0.1),
            camera.far,
            shadow_res,
        );

        let mut point_pos = [Vec4::ZERO; MAX_POINT_LIGHTS];
        let mut point_color = [Vec4::ZERO; MAX_POINT_LIGHTS];
        let light_count = frame.point_lights.len().min(MAX_POINT_LIGHTS);
        for (i, light) in frame.point_lights.iter().take(MAX_POINT_LIGHTS).enumerate() {
            point_pos[i] = Vec4::new(
                light.position.x,
                light.position.y,
                light.position.z,
                light.radius,
            );
            point_color[i] =
                Vec4::new(light.color.x, light.color.y, light.color.z, light.intensity);
        }

        let globals = Globals {
            view,
            proj,
            view_proj,
            inv_view_proj: view_proj.inverse(),
            prev_view_proj,
            camera_pos: camera.eye.extend(1.0),
            camera_forward: camera.forward().extend(light_count as f32),
            light_dir: light_dir.extend(0.0),
            light_color: frame.directional.color.extend(frame.directional.intensity),
            ambient_sky: frame.ambient_sky.extend(frame.ambient_intensity),
            ambient_ground: frame.ambient_ground.extend(0.0),
            shadow_cascade0: c0,
            shadow_cascade1: c1,
            cascade_splits: Vec4::new(
                split0,
                camera.far,
                shadow_res as f32,
                if quality.shadows { 0.0009 } else { 0.0 },
            ),
            viewport: Vec4::new(
                self.width as f32,
                self.height as f32,
                1.0 / self.width as f32,
                1.0 / self.height as f32,
            ),
            near_far: Vec4::new(camera.near, camera.far, frame.exposure, frame.time_s),
            params: Vec4::new(
                if quality.bloom { 0.55 } else { 0.0 },
                if quality.ssao { 0.85 } else { 0.0 },
                if quality.fog { frame.fog_density } else { 0.0 },
                0.35,
            ),
            params2: Vec4::new(
                if quality.motion_blur { 0.65 } else { 0.0 },
                if quality.shadow_pcf { 1.0 } else { 0.0 },
                if quality.shadows { 1.0 } else { 0.0 },
                0.0,
            ),
            point_pos,
            point_color,
        };
        self.queue
            .write_buffer(&self.globals_buffer, 0, bytemuck::bytes_of(&globals));

        // Build model uniform table: main draws, then shadow entries per cascade.
        let mut entries: Vec<ModelUniform> = Vec::with_capacity(frame.draws.len() * 3);
        let mut main_offsets: Vec<u32> = Vec::with_capacity(frame.draws.len());
        let mut shadow_offsets: [Vec<u32>; SHADOW_CASCADES] = [Vec::new(), Vec::new()];
        let mut shadow_draws: [Vec<usize>; SHADOW_CASCADES] = [Vec::new(), Vec::new()];
        for draw in &frame.draws {
            main_offsets.push(entries.len() as u32 * MODEL_STRIDE as u32);
            entries.push(ModelUniform {
                model: draw.transform,
                params: [0.0; 4],
            });
        }
        if quality.shadows {
            for cascade in 0..cascades as usize {
                for (draw_index, draw) in frame.draws.iter().enumerate() {
                    if !draw.cast_shadow {
                        continue;
                    }
                    let offset = entries.len() as u32 * MODEL_STRIDE as u32;
                    entries.push(ModelUniform {
                        model: draw.transform,
                        params: [cascade as f32, 0.0, 0.0, 0.0],
                    });
                    shadow_offsets[cascade].push(offset);
                    shadow_draws[cascade].push(draw_index);
                }
            }
        }
        self.ensure_model_capacity(entries.len().max(1));
        for (i, entry) in entries.iter().enumerate() {
            self.queue.write_buffer(
                &self.model_buffer,
                i as u64 * MODEL_STRIDE,
                bytemuck::bytes_of(entry),
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame-encoder"),
            });

        // --- Shadow passes ---
        if quality.shadows {
            for cascade in 0..cascades as usize {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shadow-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.targets.shadow_layer_views[cascade],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.shadow_pipeline);
                pass.set_bind_group(0, &self.targets.globals_only_bind_group, &[]);
                for (slot, offset) in shadow_offsets[cascade].iter().enumerate() {
                    let draw = &frame.draws[shadow_draws[cascade][slot]];
                    let mesh = &self.meshes[draw.mesh.0];
                    if mesh.index_count == 0 {
                        continue;
                    }
                    pass.set_bind_group(1, &self.model_bind_group, &[*offset]);
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
        }

        // --- Main PBR pass ---
        {
            let clear = wgpu::Color {
                r: (frame.ambient_sky.x * frame.ambient_intensity) as f64 * 0.10,
                g: (frame.ambient_sky.y * frame.ambient_intensity) as f64 * 0.10,
                b: (frame.ambient_sky.z * frame.ambient_intensity) as f64 * 0.10,
                a: 1.0,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pbr-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pbr_pipeline);
            pass.set_bind_group(0, &self.targets.globals_bind_group, &[]);
            for (draw_index, draw) in frame.draws.iter().enumerate() {
                let mesh = &self.meshes[draw.mesh.0];
                if mesh.index_count == 0 {
                    continue;
                }
                pass.set_bind_group(1, &self.materials[draw.material.0].bind_group, &[]);
                pass.set_bind_group(2, &self.model_bind_group, &[main_offsets[draw_index]]);
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        }

        // --- Bloom passes ---
        let run_fs_pass = |encoder: &mut wgpu::CommandEncoder,
                           label: &str,
                           target: &wgpu::TextureView,
                           pipeline: &wgpu::RenderPipeline,
                           bind_group: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        };
        run_fs_pass(
            &mut encoder,
            "bloom-bright",
            &self.targets.bloom_bright_view,
            &self.bloom_bright_pipeline,
            &self.targets.bloom_groups[0],
        );
        run_fs_pass(
            &mut encoder,
            "bloom-blur-h",
            &self.targets.bloom_a_view,
            &self.bloom_blur_h_pipeline,
            &self.targets.bloom_groups[1],
        );
        run_fs_pass(
            &mut encoder,
            "bloom-blur-v",
            &self.targets.bloom_b_view,
            &self.bloom_blur_v_pipeline,
            &self.targets.bloom_groups[2],
        );

        // --- Post pass ---
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.ldr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.post_pipeline);
            pass.set_bind_group(0, &self.targets.post_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        // --- UI pass ---
        if !frame.ui.quads.is_empty() {
            let mut vertices: Vec<UiVertex> = Vec::with_capacity(frame.ui.quads.len() * 6);
            let atlas_w = self.ui_atlas_size[0].max(1.0);
            let atlas_h = self.ui_atlas_size[1].max(1.0);
            for quad in &frame.ui.quads {
                let u0 = quad.uv_rect[0] / atlas_w;
                let v0 = quad.uv_rect[1] / atlas_h;
                let u1 = quad.uv_rect[2] / atlas_w;
                let v1 = quad.uv_rect[3] / atlas_h;
                let x0 = quad.x;
                let y0 = quad.y;
                let x1 = quad.x + quad.width;
                let y1 = quad.y + quad.height;
                let c = quad.color;
                let corners = [
                    ([x0, y0], [u0, v0]),
                    ([x1, y0], [u1, v0]),
                    ([x1, y1], [u1, v1]),
                    ([x0, y0], [u0, v0]),
                    ([x1, y1], [u1, v1]),
                    ([x0, y1], [u0, v1]),
                ];
                for (pos, uv) in corners {
                    vertices.push(UiVertex { pos, uv, color: c });
                }
            }
            if vertices.len() > self.ui_vertex_capacity {
                self.ui_vertex_capacity = vertices.len().next_power_of_two();
                self.ui_vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ui-vertices"),
                    size: self.ui_vertex_capacity as u64 * std::mem::size_of::<UiVertex>() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            self.queue
                .write_buffer(&self.ui_vertex_buffer, 0, bytemuck::cast_slice(&vertices));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.ldr_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.ui_pipeline);
            pass.set_bind_group(0, &self.targets.globals_only_bind_group, &[]);
            pass.set_bind_group(1, &self.ui_bind_group, &[]);
            pass.set_vertex_buffer(0, self.ui_vertex_buffer.slice(..));
            pass.draw(0..vertices.len() as u32, 0..1);
        }

        self.queue.submit(Some(encoder.finish()));
        self.last_view_proj = Some(view_proj);
        self.frame_counter += 1;

        // --- Present if windowed ---
        if self.surface.is_some() {
            let frame_result = {
                let state = self.surface.as_ref().expect("checked above");
                state.surface.get_current_texture()
            };
            match frame_result {
                Ok(output) => {
                    let view = output
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    let mut encoder =
                        self.device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                label: Some("present-encoder"),
                            });
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("blit-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.blit_pipeline);
                    pass.set_bind_group(0, &self.targets.blit_bind_group, &[]);
                    pass.draw(0..3, 0..1);
                    drop(pass);
                    self.queue.submit(Some(encoder.finish()));
                    output.present();
                }
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    if let Some(state) = self.surface.as_mut() {
                        state.surface.configure(&self.device, &state.config);
                    }
                }
                Err(err) => return Err(RenderError::Surface(err.to_string())),
            }
        }
        Ok(())
    }

    /// Read back the final LDR target as tightly packed RGBA8 pixels.
    pub fn capture_rgba8(&self) -> Result<Vec<u8>, RenderError> {
        let width = self.width;
        let height = self.height;
        let unpadded = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture-buffer"),
            size: (padded * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("capture-encoder"),
            });
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &self.targets.ldr_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|err| RenderError::Capture(format!("map channel closed: {err}")))?
            .map_err(|err| RenderError::Capture(format!("map failed: {err}")))?;
        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity((unpadded * height) as usize);
        for row in 0..height as usize {
            let start = row * padded as usize;
            out.extend_from_slice(&mapped[start..start + unpadded as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(out)
    }

    /// Capture the current frame and write it as a PNG file.
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), RenderError> {
        let path = path.as_ref();
        let rgba = self.capture_rgba8()?;
        let image = image::RgbaImage::from_raw(self.width, self.height, rgba)
            .ok_or_else(|| RenderError::Capture("invalid image buffer size".into()))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|source| RenderError::Image {
                    path: parent.display().to_string(),
                    message: source.to_string(),
                })?;
            }
        }
        image.save(path).map_err(|source| RenderError::Image {
            path: path.display().to_string(),
            message: source.to_string(),
        })
    }
}

fn ui_vertex_capacity_initial() -> usize {
    1024
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globals_layout_is_multiple_of_16_bytes() {
        assert_eq!(std::mem::size_of::<Globals>() % 16, 0);
        assert_eq!(std::mem::size_of::<Globals>(), 752);
        assert_eq!(std::mem::size_of::<ModelUniform>(), 80);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 32);
        assert_eq!(std::mem::size_of::<UiVertex>(), 32);
    }
}
