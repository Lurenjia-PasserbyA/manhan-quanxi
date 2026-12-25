// SPDX-License-Identifier: Apache-2.0
//! Asset layer: hashing, manifests, metadata queries, procedural texture and
//! audio synthesis, and KTX2 container encoding/decoding.

pub mod audio_synth;
pub mod hash;
pub mod ktx2;
pub mod library;
pub mod manifest;
pub mod texture_synth;

use thiserror::Error;

pub use audio_synth::{
    bake_all_sfx, encode_wav_mono16, sfx_seed_manifest, synth_sfx, write_sfx_files, SoundPreset,
    SFX_PRESETS,
};
pub use hash::{sha256_bytes, sha256_hex};
pub use ktx2::{
    decode_ktx2, encode_ktx2, Ktx2EncodeOptions, DEFAULT_ZSTD_LEVEL, ZSTD_LEVEL_MAX, ZSTD_LEVEL_MIN,
};
pub use library::{AssetHandle, AssetLibrary};
pub use manifest::{AssetKind, AssetManifest, AssetMetadata, AssetStatus, ASSET_SCHEMA};
pub use texture_synth::{
    generate_mips, generate_pbr_set, write_pbr_files, write_pbr_files_with_options, PbrSet,
    SurfaceKind, TextureData,
};

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("io error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid asset manifest: {0}")]
    InvalidManifest(String),
    #[error("asset `{0}` was not found in the manifest")]
    NotFound(String),
    #[error("asset `{id}` has status `{status}` and is not approved for runtime use")]
    NotApproved { id: String, status: String },
    #[error("hash mismatch for asset `{id}`: expected {expected}, got {actual}")]
    HashMismatch {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("ktx2 error: {0}")]
    Ktx2(String),
    #[error("zstd error: {0}")]
    Zstd(String),
    #[error("invalid texture data: {0}")]
    InvalidTexture(String),
    #[error("audio synthesis error: {0}")]
    Audio(String),
}
