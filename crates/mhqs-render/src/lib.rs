// SPDX-License-Identifier: Apache-2.0
//! Renderer: wgpu device/surface management, forward PBR, CSM shadows,
//! post-processing chain, UI overlay, and offscreen screenshot capture.

pub mod camera;
pub mod mesh;
pub mod quality;
pub mod renderer;
pub mod ui;

pub use camera::Camera;
pub use mesh::{MeshData, Vertex};
pub use quality::{QualityConfig, QualitySettings};
pub use renderer::{
    DirectionalLight, DrawCall, FrameScene, MaterialHandle, MaterialTextures, MeshHandle,
    PointLight, RenderError, Renderer, RendererConfig,
};
pub use ui::{UiDrawList, UiQuad};
