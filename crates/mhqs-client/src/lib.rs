// SPDX-License-Identifier: Apache-2.0
//! Client library: scene composition, camera modes, headless deterministic
//! session and the interactive window loop for 《满汉全席》.

pub mod scene;
pub mod session;
pub mod view;
pub mod window;

use mhqs_animation::AnimError;
use mhqs_asset::AssetError;
use mhqs_audio::AudioError;
use mhqs_data::DataError;
use mhqs_render::RenderError;
use mhqs_scene::MapError;
use mhqs_ui::UiError;
use thiserror::Error;

pub use scene::RenderScene;
pub use session::{HeadlessSession, SessionConfig, FIXED_DT, FIXED_HZ};
pub use view::{CameraRig, ViewMode};
pub use window::run_windowed;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("render error: {0}")]
    Render(#[from] RenderError),
    #[error("asset error: {0}")]
    Asset(#[from] AssetError),
    #[error("map error: {0}")]
    Map(#[from] MapError),
    #[error("audio error: {0}")]
    Audio(#[from] AudioError),
    #[error("animation error: {0}")]
    Animation(#[from] AnimError),
    #[error("ui error: {0}")]
    Ui(#[from] UiError),
    #[error("data error: {0}")]
    Data(#[from] DataError),
    #[error("io error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Message(String),
}
