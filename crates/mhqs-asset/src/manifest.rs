// SPDX-License-Identifier: Apache-2.0
//! Asset manifest schema (`mhqs.assets.v1`): source, license, hash and review
//! status for every official asset.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hash::sha256_hex;
use crate::AssetError;

pub const ASSET_SCHEMA: &str = "mhqs.assets.v1";

/// Lifecycle status of an asset. Only [`AssetStatus::Approved`] may be handed
/// to the runtime renderer/audio layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetStatus {
    Raw,
    Scanning,
    Approved,
    Quarantine,
    Removed,
}

impl AssetStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AssetStatus::Raw => "raw",
            AssetStatus::Scanning => "scanning",
            AssetStatus::Approved => "approved",
            AssetStatus::Quarantine => "quarantine",
            AssetStatus::Removed => "removed",
        }
    }

    pub fn is_runtime_allowed(self) -> bool {
        self == AssetStatus::Approved
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Texture,
    NormalMap,
    OrmMap,
    Audio,
    Model,
    Ui,
    Map,
    Config,
    Other,
}

impl AssetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AssetKind::Texture => "texture",
            AssetKind::NormalMap => "normal_map",
            AssetKind::OrmMap => "orm_map",
            AssetKind::Audio => "audio",
            AssetKind::Model => "model",
            AssetKind::Ui => "ui",
            AssetKind::Map => "map",
            AssetKind::Config => "config",
            AssetKind::Other => "other",
        }
    }
}

/// Metadata for one asset file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetMetadata {
    pub id: String,
    pub kind: AssetKind,
    /// Path relative to the repository root.
    pub path: String,
    /// Origin of the asset, e.g. `procedural:mhqs-asset-baker`.
    pub source: String,
    /// SPDX license identifier or short name, e.g. `Apache-2.0`.
    pub license: String,
    /// Lowercase hex SHA-256 of the file bytes.
    pub sha256: String,
    pub status: AssetStatus,
    pub version: u32,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub description: Option<String>,
}

impl AssetMetadata {
    /// Build metadata for an existing file, computing its hash.
    pub fn from_file(
        id: impl Into<String>,
        kind: AssetKind,
        path: impl Into<String>,
        source: impl Into<String>,
        license: impl Into<String>,
        root: &Path,
    ) -> Result<Self, AssetError> {
        let path = path.into();
        let full = root.join(&path);
        let bytes = std::fs::read(&full).map_err(|source_err| AssetError::Io {
            path: full.display().to_string(),
            source: source_err,
        })?;
        Ok(Self {
            id: id.into(),
            kind,
            path,
            source: source.into(),
            license: license.into(),
            sha256: sha256_hex(&bytes),
            status: AssetStatus::Approved,
            version: 1,
            seed: None,
            description: None,
        })
    }

    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = Some(seed);
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// A named collection of asset metadata entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetManifest {
    pub schema: String,
    pub generated_by: String,
    pub assets: Vec<AssetMetadata>,
}

impl AssetManifest {
    pub fn new(generated_by: impl Into<String>) -> Self {
        Self {
            schema: ASSET_SCHEMA.to_string(),
            generated_by: generated_by.into(),
            assets: Vec::new(),
        }
    }

    pub fn push(&mut self, metadata: AssetMetadata) {
        self.assets.push(metadata);
    }

    pub fn find(&self, id: &str) -> Option<&AssetMetadata> {
        self.assets.iter().find(|asset| asset.id == id)
    }

    pub fn by_kind(&self, kind: AssetKind) -> Vec<&AssetMetadata> {
        self.assets.iter().filter(|a| a.kind == kind).collect()
    }

    /// Structural validation: schema, unique IDs, safe relative paths, hash
    /// format, and non-empty source/license.
    pub fn validate(&self) -> Result<(), AssetError> {
        let invalid =
            |msg: String| -> Result<(), AssetError> { Err(AssetError::InvalidManifest(msg)) };
        if self.schema != ASSET_SCHEMA {
            return invalid(format!(
                "unsupported schema `{}`, expected `{ASSET_SCHEMA}`",
                self.schema
            ));
        }
        let mut ids = HashSet::new();
        for asset in &self.assets {
            if asset.id.trim().is_empty() {
                return invalid("asset id must not be empty".into());
            }
            if !ids.insert(asset.id.as_str()) {
                return invalid(format!("duplicate asset id `{}`", asset.id));
            }
            if asset.path.trim().is_empty()
                || Path::new(&asset.path).is_absolute()
                || asset.path.split(['/', '\\']).any(|part| part == "..")
            {
                return invalid(format!(
                    "asset `{}` has unsafe or empty path `{}`",
                    asset.id, asset.path
                ));
            }
            if asset.source.trim().is_empty() {
                return invalid(format!("asset `{}` is missing source", asset.id));
            }
            if asset.license.trim().is_empty() {
                return invalid(format!("asset `{}` is missing license", asset.id));
            }
            if asset.sha256.len() != 64
                || !asset
                    .sha256
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            {
                return invalid(format!(
                    "asset `{}` has invalid sha256 `{}`",
                    asset.id, asset.sha256
                ));
            }
            if asset.version == 0 {
                return invalid(format!("asset `{}` must have version >= 1", asset.id));
            }
        }
        Ok(())
    }

    /// Verify that every listed file exists under `root` and matches its hash.
    pub fn verify_files(&self, root: &Path) -> Result<(), AssetError> {
        self.validate()?;
        for asset in &self.assets {
            let full = root.join(&asset.path);
            let bytes = std::fs::read(&full).map_err(|source| AssetError::Io {
                path: full.display().to_string(),
                source,
            })?;
            let actual = sha256_hex(&bytes);
            if actual != asset.sha256 {
                return Err(AssetError::HashMismatch {
                    id: asset.id.clone(),
                    expected: asset.sha256.clone(),
                    actual,
                });
            }
        }
        Ok(())
    }

    /// Read an asset's bytes, enforcing that it is approved and its hash matches.
    pub fn read_approved(&self, root: &Path, id: &str) -> Result<Vec<u8>, AssetError> {
        let meta = self
            .find(id)
            .ok_or_else(|| AssetError::NotFound(id.to_string()))?;
        if !meta.status.is_runtime_allowed() {
            return Err(AssetError::NotApproved {
                id: meta.id.clone(),
                status: meta.status.as_str().to_string(),
            });
        }
        let full = root.join(&meta.path);
        let bytes = std::fs::read(&full).map_err(|source| AssetError::Io {
            path: full.display().to_string(),
            source,
        })?;
        let actual = sha256_hex(&bytes);
        if actual != meta.sha256 {
            return Err(AssetError::HashMismatch {
                id: meta.id.clone(),
                expected: meta.sha256.clone(),
                actual,
            });
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn official_manifest_is_valid_and_verified() {
        let manifest_path = root().join("assets/manifests/official_assets.json");
        let text = std::fs::read_to_string(&manifest_path)
            .expect("assets/manifests/official_assets.json must exist (run mhqs-asset-baker)");
        let manifest: AssetManifest = serde_json::from_str(&text).unwrap();
        manifest.verify_files(&root()).unwrap();
        assert!(!manifest.assets.is_empty());
        assert!(manifest.find("map.basic_kitchen").is_some());
        for asset in &manifest.assets {
            assert_eq!(asset.status, AssetStatus::Approved, "{}", asset.id);
            // Generated assets are Apache-2.0; the Noto CJK font subset keeps OFL-1.1.
            let expected_license = if asset.id.starts_with("font.") {
                "OFL-1.1"
            } else {
                "Apache-2.0"
            };
            assert_eq!(asset.license, expected_license, "{}", asset.id);
            assert!(!asset.source.is_empty());
        }
    }

    #[test]
    fn validation_rejects_duplicates_and_bad_paths() {
        let mut manifest = AssetManifest::new("test");
        let asset = AssetMetadata {
            id: "a".into(),
            kind: AssetKind::Other,
            path: "../secret".into(),
            source: "test".into(),
            license: "Apache-2.0".into(),
            sha256: "0".repeat(64),
            status: AssetStatus::Approved,
            version: 1,
            seed: None,
            description: None,
        };
        manifest.push(asset.clone());
        assert!(matches!(
            manifest.validate(),
            Err(AssetError::InvalidManifest(_))
        ));
        manifest.assets[0].path = "assets/a.txt".into();
        manifest.validate().unwrap();
        manifest.push(asset);
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn only_approved_assets_are_readable() {
        let dir = std::env::temp_dir().join(format!("mhqs-asset-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut manifest = AssetManifest::new("test");
        manifest.push(AssetMetadata {
            id: "a".into(),
            kind: AssetKind::Other,
            path: "a.bin".into(),
            source: "test".into(),
            license: "Apache-2.0".into(),
            sha256: sha256_hex(b"hello"),
            status: AssetStatus::Quarantine,
            version: 1,
            seed: None,
            description: None,
        });
        let err = manifest.read_approved(&dir, "a").unwrap_err();
        assert!(matches!(err, AssetError::NotApproved { .. }));
        manifest.assets[0].status = AssetStatus::Approved;
        assert_eq!(manifest.read_approved(&dir, "a").unwrap(), b"hello");
        manifest.assets[0].sha256 = "0".repeat(64);
        assert!(matches!(
            manifest.read_approved(&dir, "a"),
            Err(AssetError::HashMismatch { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
