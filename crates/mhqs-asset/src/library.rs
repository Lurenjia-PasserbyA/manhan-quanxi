// SPDX-License-Identifier: Apache-2.0
//! Asset library: manifest discovery, metadata queries, reference counting and
//! hot-reload checks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::hash::sha256_hex;
use crate::manifest::{AssetKind, AssetManifest, AssetMetadata};
use crate::AssetError;

/// A registered handle for an in-memory asset. Dropping it releases one
/// reference; bytes are retained until the last handle is released.
#[derive(Debug)]
pub struct AssetHandle {
    id: String,
    generation: u64,
}

impl AssetHandle {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

struct CachedAsset {
    bytes: Vec<u8>,
    refs: usize,
    generation: u64,
    loaded_at: SystemTime,
}

struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

/// Runtime asset library backed by a manifest file on disk.
pub struct AssetLibrary {
    root: PathBuf,
    manifest_path: PathBuf,
    manifest: AssetManifest,
    cache: HashMap<String, CachedAsset>,
    stamps: HashMap<String, FileStamp>,
    generation: u64,
    hot_reload_hits: u64,
}

impl AssetLibrary {
    /// Open a library from a manifest file. `root` is the base directory that
    /// asset paths are relative to.
    pub fn open(
        root: impl AsRef<Path>,
        manifest_path: impl AsRef<Path>,
    ) -> Result<Self, AssetError> {
        let root = root.as_ref().to_path_buf();
        let manifest_path = manifest_path.as_ref().to_path_buf();
        let manifest = Self::load_manifest(&manifest_path)?;
        Ok(Self {
            root,
            manifest_path,
            manifest,
            cache: HashMap::new(),
            stamps: HashMap::new(),
            generation: 0,
            hot_reload_hits: 0,
        })
    }

    fn load_manifest(path: &Path) -> Result<AssetManifest, AssetError> {
        let text = std::fs::read_to_string(path).map_err(|source| AssetError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let manifest: AssetManifest = serde_json::from_str(&text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    pub fn manifest(&self) -> &AssetManifest {
        &self.manifest
    }

    pub fn metadata(&self, id: &str) -> Option<&AssetMetadata> {
        self.manifest.find(id)
    }

    pub fn by_kind(&self, kind: AssetKind) -> Vec<&AssetMetadata> {
        self.manifest.by_kind(kind)
    }

    /// Re-read the manifest file from disk (e.g. after baking new assets).
    pub fn reload_manifest(&mut self) -> Result<(), AssetError> {
        self.manifest = Self::load_manifest(&self.manifest_path)?;
        // Drop cache entries that are no longer approved or whose file changed on disk.
        let Self {
            root,
            manifest,
            cache,
            stamps,
            generation,
            ..
        } = self;
        cache.retain(|id, cached| match manifest.find(id) {
            Some(meta) if meta.status.is_runtime_allowed() => {
                let full = root.join(&meta.path);
                match (stamps.get(&meta.path), file_stamp(&full)) {
                    (Some(known), Some(now)) => {
                        known.len == now.len
                            && known.modified == now.modified
                            && cached.generation == *generation
                    }
                    _ => true,
                }
            }
            _ => false,
        });
        Ok(())
    }

    /// Time at which a cached asset was last loaded or reloaded.
    pub fn cached_loaded_at(&self, id: &str) -> Option<SystemTime> {
        self.cache.get(id).map(|c| c.loaded_at)
    }

    /// Load an asset's bytes and hold a reference. Non-approved assets are rejected.
    pub fn acquire(&mut self, id: &str) -> Result<(AssetHandle, &[u8]), AssetError> {
        let meta = self
            .manifest
            .find(id)
            .ok_or_else(|| AssetError::NotFound(id.to_string()))?
            .clone();
        if !meta.status.is_runtime_allowed() {
            return Err(AssetError::NotApproved {
                id: meta.id.clone(),
                status: meta.status.as_str().to_string(),
            });
        }
        if !self.cache.contains_key(id) {
            let full = self.root.join(&meta.path);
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
            if let Some(stamp) = file_stamp(&full) {
                self.stamps.insert(meta.path.clone(), stamp);
            }
            self.generation += 1;
            self.cache.insert(
                id.to_string(),
                CachedAsset {
                    bytes,
                    refs: 0,
                    generation: self.generation,
                    loaded_at: SystemTime::now(),
                },
            );
        }
        let cached = self.cache.get_mut(id).expect("asset just inserted");
        cached.refs += 1;
        Ok((
            AssetHandle {
                id: id.to_string(),
                generation: cached.generation,
            },
            cached.bytes.as_slice(),
        ))
    }

    /// Release one reference to an asset; returns true when the cache entry was dropped.
    pub fn release(&mut self, handle: AssetHandle) -> bool {
        let Some(cached) = self.cache.get_mut(&handle.id) else {
            return false;
        };
        if cached.refs > 0 {
            cached.refs -= 1;
        }
        if cached.refs == 0 {
            self.cache.remove(&handle.id);
            true
        } else {
            false
        }
    }

    pub fn ref_count(&self, id: &str) -> usize {
        self.cache.get(id).map(|c| c.refs).unwrap_or(0)
    }

    pub fn cached_bytes(&self, id: &str) -> Option<&[u8]> {
        self.cache.get(id).map(|c| c.bytes.as_slice())
    }

    pub fn is_cached(&self, id: &str) -> bool {
        self.cache.contains_key(id)
    }

    /// Check on-disk files against the recorded stamps and reload changed assets
    /// that are currently referenced. Returns the IDs that were reloaded.
    pub fn poll_hot_reload(&mut self) -> Result<Vec<String>, AssetError> {
        let mut reloaded = Vec::new();
        let ids: Vec<String> = self.cache.keys().cloned().collect();
        for id in ids {
            let Some(meta) = self.manifest.find(&id).cloned() else {
                continue;
            };
            let full = self.root.join(&meta.path);
            let Some(now) = file_stamp(&full) else {
                continue;
            };
            let changed = self
                .stamps
                .get(&meta.path)
                .map(|known| known.len != now.len || known.modified != now.modified)
                .unwrap_or(false);
            if !changed {
                continue;
            }
            let bytes = std::fs::read(&full).map_err(|source| AssetError::Io {
                path: full.display().to_string(),
                source,
            })?;
            self.generation += 1;
            self.stamps.insert(meta.path.clone(), now);
            let new_hash = sha256_hex(&bytes);
            if let Some(cached) = self.cache.get_mut(&id) {
                cached.bytes = bytes;
                cached.generation = self.generation;
                cached.loaded_at = SystemTime::now();
            }
            // Update the manifest entry hash so future verification stays consistent.
            if let Some(entry) = self.manifest.assets.iter_mut().find(|a| a.id == id) {
                entry.sha256 = new_hash;
            }
            self.hot_reload_hits += 1;
            reloaded.push(id);
        }
        reloaded.sort();
        Ok(reloaded)
    }

    pub fn hot_reload_hits(&self) -> u64 {
        self.hot_reload_hits
    }

    /// Verify all manifest files on disk.
    pub fn verify_all(&self) -> Result<(), AssetError> {
        self.manifest.verify_files(&self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256_hex;
    use crate::manifest::{AssetManifest, AssetMetadata, AssetStatus};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mhqs-lib-{}-{}-{}",
                label,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn refcounts_and_release() {
        let dir = TempDir::new("refs");
        std::fs::write(dir.0.join("tex.bin"), b"texture-bytes").unwrap();
        let mut manifest = AssetManifest::new("test");
        let mut meta = AssetMetadata::from_file(
            "tex",
            AssetKind::Texture,
            "tex.bin",
            "unit-test",
            "Apache-2.0",
            &dir.0,
        )
        .unwrap();
        manifest.push(meta.clone());
        let manifest_path = dir.0.join("manifest.json");
        std::fs::write(
            &manifest_path,
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let mut lib = AssetLibrary::open(&dir.0, &manifest_path).unwrap();
        let (h1, bytes) = lib.acquire("tex").unwrap();
        assert_eq!(bytes, b"texture-bytes");
        let (h2, _) = lib.acquire("tex").unwrap();
        assert_eq!(lib.ref_count("tex"), 2);
        assert!(!lib.release(h1));
        assert_eq!(lib.ref_count("tex"), 1);
        assert!(lib.release(h2));
        assert!(!lib.is_cached("tex"));

        // Non-approved assets are blocked.
        meta.id = "blocked".into();
        meta.status = AssetStatus::Scanning;
        manifest.push(meta);
        let manifest_path2 = dir.0.join("manifest2.json");
        std::fs::write(
            &manifest_path2,
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let mut lib2 = AssetLibrary::open(&dir.0, &manifest_path2).unwrap();
        assert!(matches!(
            lib2.acquire("blocked"),
            Err(AssetError::NotApproved { .. })
        ));
        assert!(matches!(
            lib2.acquire("missing"),
            Err(AssetError::NotFound(_))
        ));
    }

    #[test]
    fn hash_mismatch_is_detected() {
        let dir = TempDir::new("hash");
        std::fs::write(dir.0.join("a.bin"), b"good").unwrap();
        let mut manifest = AssetManifest::new("test");
        manifest.push(AssetMetadata {
            id: "a".into(),
            kind: AssetKind::Other,
            path: "a.bin".into(),
            source: "test".into(),
            license: "Apache-2.0".into(),
            sha256: sha256_hex(b"other"),
            status: AssetStatus::Approved,
            version: 1,
            seed: None,
            description: None,
        });
        let manifest_path = dir.0.join("manifest.json");
        std::fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap()).unwrap();
        let mut lib = AssetLibrary::open(&dir.0, &manifest_path).unwrap();
        assert!(matches!(
            lib.acquire("a"),
            Err(AssetError::HashMismatch { .. })
        ));
        assert!(lib.verify_all().is_err());
    }

    #[test]
    fn hot_reload_picks_up_changed_file() {
        let dir = TempDir::new("hot");
        std::fs::write(dir.0.join("a.bin"), b"v1").unwrap();
        let mut manifest = AssetManifest::new("test");
        manifest.push(
            AssetMetadata::from_file("a", AssetKind::Other, "a.bin", "test", "Apache-2.0", &dir.0)
                .unwrap(),
        );
        let manifest_path = dir.0.join("manifest.json");
        std::fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap()).unwrap();
        let mut lib = AssetLibrary::open(&dir.0, &manifest_path).unwrap();
        let (_handle, _) = lib.acquire("a").unwrap();
        let gen1 = lib.cached_bytes("a").unwrap().to_vec();
        assert_eq!(gen1, b"v1");
        assert!(lib.poll_hot_reload().unwrap().is_empty());

        // Linux mtime granularity may be coarse; change both size and content.
        std::fs::write(dir.0.join("a.bin"), b"version-2").unwrap();
        let reloaded = lib.poll_hot_reload().unwrap();
        assert_eq!(reloaded, vec!["a".to_string()]);
        assert_eq!(lib.cached_bytes("a").unwrap(), b"version-2");
        assert_eq!(lib.hot_reload_hits(), 1);
        assert!(lib.poll_hot_reload().unwrap().is_empty());
    }
}
