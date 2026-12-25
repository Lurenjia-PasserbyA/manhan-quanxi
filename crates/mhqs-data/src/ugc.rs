// SPDX-License-Identifier: Apache-2.0
//! UGC asset pipeline (M4): `raw → scanning → pending_review → approved` with
//! `quarantine` for rejected/taken-down content. Only assets in the `approved`
//! directory may ever be listed in the manifest or fetched by clients.
//!
//! Local filesystem stands in for object storage in the MVP; metadata, review
//! tasks and reports live in SQLite (schema migration v3).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use mhqs_game::CollectionEntry;

use crate::{DataError, SqliteRepository};

/// Storage zones mirroring the production object-storage layout.
pub const UGC_ZONES: [&str; 4] = ["raw", "scanning", "approved", "quarantine"];
/// Decoded byte cap for one decorative asset.
pub const UGC_MAX_BYTES: usize = 16 * 1024;
/// Format whitelist.
pub const UGC_ALLOWED_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/ktx2"];
pub const UGC_MAX_FILENAME_CHARS: usize = 96;
pub const UGC_MAX_LICENSE_CHARS: usize = 128;
pub const UGC_MAX_REPORT_DETAILS_CHARS: usize = 512;
pub const UGC_REPORT_REASONS: [&str; 4] = ["offensive", "copyright", "spam", "other"];
pub const UGC_REPORT_TARGETS: [&str; 3] = ["asset", "player", "recipe"];

/// Lifecycle of one uploaded asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetStatus {
    Pending,
    Scanning,
    PendingReview,
    Approved,
    Rejected,
    Takedown,
}

impl AssetStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AssetStatus::Pending => "pending",
            AssetStatus::Scanning => "scanning",
            AssetStatus::PendingReview => "pending_review",
            AssetStatus::Approved => "approved",
            AssetStatus::Rejected => "rejected",
            AssetStatus::Takedown => "takedown",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "pending" => Some(AssetStatus::Pending),
            "scanning" => Some(AssetStatus::Scanning),
            "pending_review" => Some(AssetStatus::PendingReview),
            "approved" => Some(AssetStatus::Approved),
            "rejected" => Some(AssetStatus::Rejected),
            "takedown" => Some(AssetStatus::Takedown),
            _ => None,
        }
    }
}

/// Persisted asset metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRecord {
    pub asset_id: String,
    pub owner_id: u64,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub status: AssetStatus,
    pub license_statement: String,
    /// Relative storage key, e.g. `raw/<asset_id>.png`.
    pub storage_key: String,
    pub version: u32,
    pub review_note: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewTaskRecord {
    pub task_id: String,
    pub asset_id: String,
    pub status: String,
    pub risk_flags: Vec<String>,
    pub reviewer: Option<String>,
    pub decision: Option<String>,
    pub notes: Option<String>,
    pub created_at_ms: u64,
    pub decided_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRecord {
    pub report_id: String,
    pub reporter_id: u64,
    pub target_type: String,
    pub target_id: String,
    pub reason: String,
    pub details: String,
    pub status: String,
    pub created_at_ms: u64,
    pub handled_at_ms: Option<u64>,
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitOutcome {
    pub asset: AssetRecord,
    pub task_id: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum UgcError {
    #[error("unsupported format `{0}` (allowed: image/png, image/jpeg, image/ktx2)")]
    UnsupportedFormat(String),
    #[error("asset payload is empty")]
    Empty,
    #[error("asset payload is {size} bytes (max {max})")]
    TooLarge { size: usize, max: usize },
    #[error("asset content does not match declared mime `{0}`")]
    ContentMismatch(String),
    #[error("duplicate content: already uploaded as `{0}`")]
    HashConflict(String),
    #[error("invalid field: {0}")]
    InvalidField(String),
    #[error("asset `{0}` not found")]
    NotFound(String),
    #[error("asset `{asset}` is not approved (status `{status}`)")]
    NotApproved { asset: String, status: String },
    #[error("asset `{0}` was taken down")]
    TakenDown(String),
    #[error("invalid asset state: {0}")]
    InvalidState(String),
    #[error("storage failure: {0}")]
    Storage(String),
}

impl From<DataError> for UgcError {
    fn from(err: DataError) -> Self {
        UgcError::Storage(err.to_string())
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Detect the real format from magic bytes.
pub fn sniff_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(&[
        0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ]) {
        Some("image/ktx2")
    } else {
        None
    }
}

fn extension_for(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        _ => "ktx2",
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Deterministic scanner: flags embedded scripts/handlers in asset payloads.
pub fn scan_risk_flags(data: &[u8]) -> Vec<String> {
    let lower: Vec<u8> = data.iter().map(|byte| byte.to_ascii_lowercase()).collect();
    let patterns: [(&str, &str); 5] = [
        ("<script", "embedded_script"),
        ("javascript:", "embedded_url"),
        ("<?php", "server_code"),
        ("onerror=", "event_handler"),
        ("#!/", "shebang"),
    ];
    patterns
        .iter()
        .filter(|(needle, _)| contains_bytes(&lower, needle.as_bytes()))
        .map(|(_, flag)| flag.to_string())
        .collect()
}

fn validate_file_name(name: &str) -> Result<(), UgcError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > UGC_MAX_FILENAME_CHARS
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err(UgcError::InvalidField(
            "file_name must be a plain name (no paths) up to 96 characters".into(),
        ));
    }
    Ok(())
}

/// Local UGC service: filesystem zones + SQLite metadata. All methods are
/// synchronous and thread-safe (`Arc<UgcService>` is shared with the server).
pub struct UgcService {
    root: PathBuf,
    repo: Mutex<SqliteRepository>,
}

impl std::fmt::Debug for UgcService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UgcService")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl UgcService {
    /// Create (or reopen) the UGC zones under `root/ugc` and migrate the DB.
    pub fn open(root: impl AsRef<Path>, db_path: impl AsRef<Path>) -> Result<Self, DataError> {
        let root = root.as_ref().join("ugc");
        for zone in UGC_ZONES {
            std::fs::create_dir_all(root.join(zone))
                .map_err(|err| DataError::Storage(format!("failed to create ugc dir: {err}")))?;
        }
        let repo = SqliteRepository::open(db_path)?;
        Ok(Self {
            root,
            repo: Mutex::new(repo),
        })
    }

    /// In-memory metadata database with file zones under `root/ugc` (tests).
    pub fn open_in_memory(root: impl AsRef<Path>) -> Result<Self, DataError> {
        let root = root.as_ref().join("ugc");
        for zone in UGC_ZONES {
            std::fs::create_dir_all(root.join(zone))
                .map_err(|err| DataError::Storage(format!("failed to create ugc dir: {err}")))?;
        }
        let repo = SqliteRepository::open_in_memory()?;
        Ok(Self {
            root,
            repo: Mutex::new(repo),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn zone_path(&self, storage_key: &str) -> PathBuf {
        self.root.join(storage_key)
    }

    fn move_zone(&self, from_key: &str, to_key: &str) -> Result<(), UgcError> {
        let from = self.zone_path(from_key);
        let to = self.zone_path(to_key);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|err| UgcError::Storage(err.to_string()))?;
        }
        std::fs::rename(&from, &to).map_err(|err| UgcError::Storage(err.to_string()))?;
        Ok(())
    }

    /// Step 1: validate and store an upload in `raw/` as `pending`.
    pub fn submit(
        &self,
        owner_id: u64,
        file_name: &str,
        mime: &str,
        data: &[u8],
        license_statement: &str,
        now_ms: u64,
    ) -> Result<SubmitOutcome, UgcError> {
        validate_file_name(file_name)?;
        if !UGC_ALLOWED_MIMES.contains(&mime) {
            return Err(UgcError::UnsupportedFormat(mime.to_string()));
        }
        let license = license_statement.trim();
        if license.is_empty() || license.chars().count() > UGC_MAX_LICENSE_CHARS {
            return Err(UgcError::InvalidField(
                "license_statement must be 1..=128 characters".into(),
            ));
        }
        if data.is_empty() {
            return Err(UgcError::Empty);
        }
        if data.len() > UGC_MAX_BYTES {
            return Err(UgcError::TooLarge {
                size: data.len(),
                max: UGC_MAX_BYTES,
            });
        }
        match sniff_mime(data) {
            Some(detected) if detected == mime => {}
            _ => return Err(UgcError::ContentMismatch(mime.to_string())),
        }
        let sha256 = sha256_hex(data);
        let asset_id = format!("asset:{}", &sha256[..16]);
        let task_id = format!("task:{}", &sha256[..16]);

        let mut repo = self.repo.lock().expect("ugc repo lock");
        if let Some(existing) = repo.find_asset_by_hash(&sha256)? {
            return Err(UgcError::HashConflict(existing.asset_id));
        }
        let storage_key = format!("raw/{asset_id}.{}", extension_for(mime));
        let path = self.zone_path(&storage_key);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| UgcError::Storage(err.to_string()))?;
        }
        std::fs::write(&path, data).map_err(|err| UgcError::Storage(err.to_string()))?;

        let asset = AssetRecord {
            asset_id: asset_id.clone(),
            owner_id,
            file_name: file_name.trim().to_string(),
            mime: mime.to_string(),
            size_bytes: data.len(),
            sha256: sha256.clone(),
            status: AssetStatus::Pending,
            license_statement: license.to_string(),
            storage_key,
            version: 1,
            review_note: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        let task = ReviewTaskRecord {
            task_id: task_id.clone(),
            asset_id,
            status: "pending".into(),
            risk_flags: Vec::new(),
            reviewer: None,
            decision: None,
            notes: None,
            created_at_ms: now_ms,
            decided_at_ms: None,
        };
        repo.insert_asset(&asset)?;
        repo.insert_review_task(&task)?;
        Ok(SubmitOutcome { asset, task_id })
    }

    /// Step 2: deterministic scan. Clean assets become `pending_review` and
    /// move to `scanning/`; risky assets are quarantined and rejected.
    pub fn scan(&self, asset_id: &str, now_ms: u64) -> Result<AssetRecord, UgcError> {
        let mut repo = self.repo.lock().expect("ugc repo lock");
        let Some(mut asset) = repo.load_asset(asset_id)? else {
            return Err(UgcError::NotFound(asset_id.to_string()));
        };
        if asset.status != AssetStatus::Pending {
            return Ok(asset);
        }
        asset.status = AssetStatus::Scanning;
        asset.updated_at_ms = now_ms;
        repo.update_asset(&asset)?;

        let raw_path = self.zone_path(&asset.storage_key);
        let data = std::fs::read(&raw_path).map_err(|err| UgcError::Storage(err.to_string()))?;
        let mut flags = Vec::new();
        if sniff_mime(&data) != Some(asset.mime.as_str()) {
            flags.push("magic_mismatch".to_string());
        }
        if sha256_hex(&data) != asset.sha256 {
            flags.push("hash_mismatch".to_string());
        }
        flags.extend(scan_risk_flags(&data));
        flags.sort();
        flags.dedup();

        let task = repo
            .list_review_tasks_for_asset(asset_id)?
            .into_iter()
            .next();
        let ext = extension_for(&asset.mime);
        if flags.is_empty() {
            let new_key = format!("scanning/{asset_id}.{ext}");
            self.move_zone(&asset.storage_key, &new_key)?;
            asset.storage_key = new_key;
            asset.status = AssetStatus::PendingReview;
            asset.updated_at_ms = now_ms;
            repo.update_asset(&asset)?;
            if let Some(mut task) = task {
                task.status = "pending_review".into();
                repo.update_review_task(&task)?;
            }
        } else {
            let new_key = format!("quarantine/{asset_id}.{ext}");
            self.move_zone(&asset.storage_key, &new_key)?;
            asset.storage_key = new_key;
            asset.status = AssetStatus::Rejected;
            asset.review_note = Some(format!("auto-scan rejected: {}", flags.join(", ")));
            asset.updated_at_ms = now_ms;
            repo.update_asset(&asset)?;
            if let Some(mut task) = task {
                task.status = "rejected".into();
                task.decision = Some("rejected".into());
                task.notes = Some(format!("auto-scan: {}", flags.join(", ")));
                task.risk_flags = flags;
                task.decided_at_ms = Some(now_ms);
                repo.update_review_task(&task)?;
            }
        }
        Ok(asset)
    }

    /// Convenience: submit + scan in one call (used by the server upload path).
    pub fn submit_and_scan(
        &self,
        owner_id: u64,
        file_name: &str,
        mime: &str,
        data: &[u8],
        license_statement: &str,
        now_ms: u64,
    ) -> Result<SubmitOutcome, UgcError> {
        let outcome = self.submit(owner_id, file_name, mime, data, license_statement, now_ms)?;
        let asset = self.scan(&outcome.asset.asset_id, now_ms)?;
        Ok(SubmitOutcome {
            asset,
            task_id: outcome.task_id,
        })
    }

    /// Step 3: human moderation. Only `pending_review` assets can be decided.
    pub fn review(
        &self,
        asset_id: &str,
        approve: bool,
        reviewer: &str,
        notes: &str,
        now_ms: u64,
    ) -> Result<AssetRecord, UgcError> {
        if reviewer.trim().is_empty() {
            return Err(UgcError::InvalidField("reviewer must not be empty".into()));
        }
        let mut repo = self.repo.lock().expect("ugc repo lock");
        let Some(mut asset) = repo.load_asset(asset_id)? else {
            return Err(UgcError::NotFound(asset_id.to_string()));
        };
        if asset.status != AssetStatus::PendingReview {
            return Err(UgcError::InvalidState(format!(
                "asset `{asset_id}` is `{}` (expected `pending_review`)",
                asset.status.as_str()
            )));
        }
        let ext = extension_for(&asset.mime);
        let new_key = if approve {
            format!("approved/{asset_id}.{ext}")
        } else {
            format!("quarantine/{asset_id}.{ext}")
        };
        self.move_zone(&asset.storage_key, &new_key)?;
        asset.storage_key = new_key;
        asset.status = if approve {
            AssetStatus::Approved
        } else {
            AssetStatus::Rejected
        };
        let note = notes.trim();
        asset.review_note = if note.is_empty() {
            None
        } else {
            Some(note.to_string())
        };
        asset.updated_at_ms = now_ms;
        repo.update_asset(&asset)?;
        let tasks = repo.list_review_tasks_for_asset(asset_id)?;
        if let Some(mut task) = tasks.into_iter().next() {
            task.status = "decided".into();
            task.reviewer = Some(reviewer.trim().to_string());
            task.decision = Some(if approve { "approved" } else { "rejected" }.into());
            task.notes = asset.review_note.clone();
            task.decided_at_ms = Some(now_ms);
            repo.update_review_task(&task)?;
        }
        Ok(asset)
    }

    /// Takedown an approved asset (report handling). Moves it out of
    /// `approved/` so it can never be served again.
    pub fn takedown(
        &self,
        asset_id: &str,
        reason: &str,
        now_ms: u64,
    ) -> Result<AssetRecord, UgcError> {
        let mut repo = self.repo.lock().expect("ugc repo lock");
        let Some(mut asset) = repo.load_asset(asset_id)? else {
            return Err(UgcError::NotFound(asset_id.to_string()));
        };
        if asset.status != AssetStatus::Approved {
            return Err(UgcError::InvalidState(format!(
                "asset `{asset_id}` is `{}` (expected `approved`)",
                asset.status.as_str()
            )));
        }
        let ext = extension_for(&asset.mime);
        let new_key = format!("quarantine/{asset_id}.{ext}");
        self.move_zone(&asset.storage_key, &new_key)?;
        asset.storage_key = new_key;
        asset.status = AssetStatus::Takedown;
        asset.review_note = Some(if reason.trim().is_empty() {
            "taken down".into()
        } else {
            reason.trim().to_string()
        });
        asset.updated_at_ms = now_ms;
        repo.update_asset(&asset)?;
        Ok(asset)
    }

    pub fn get(&self, asset_id: &str) -> Result<Option<AssetRecord>, UgcError> {
        let repo = self.repo.lock().expect("ugc repo lock");
        Ok(repo.load_asset(asset_id)?)
    }

    /// Only `approved` assets are advertised to clients.
    pub fn manifest(&self) -> Result<Vec<AssetRecord>, UgcError> {
        let repo = self.repo.lock().expect("ugc repo lock");
        Ok(repo.list_assets_by_status(AssetStatus::Approved)?)
    }

    /// Read bytes for an approved asset; verifies the stored hash.
    pub fn fetch_approved(&self, asset_id: &str) -> Result<(AssetRecord, Vec<u8>), UgcError> {
        let asset = self
            .get(asset_id)?
            .ok_or_else(|| UgcError::NotFound(asset_id.to_string()))?;
        match asset.status {
            AssetStatus::Approved => {}
            AssetStatus::Takedown => return Err(UgcError::TakenDown(asset_id.to_string())),
            other => {
                return Err(UgcError::NotApproved {
                    asset: asset_id.to_string(),
                    status: other.as_str().to_string(),
                })
            }
        }
        if !asset.storage_key.starts_with("approved/") {
            return Err(UgcError::Storage(format!(
                "approved asset `{asset_id}` points outside approved zone"
            )));
        }
        let path = self.zone_path(&asset.storage_key);
        let data = std::fs::read(&path).map_err(|err| UgcError::Storage(err.to_string()))?;
        if sha256_hex(&data) != asset.sha256 {
            return Err(UgcError::Storage(format!(
                "approved asset `{asset_id}` failed hash verification"
            )));
        }
        Ok((asset, data))
    }

    /// Store a user report. Reports never auto-remove content; moderators act.
    pub fn report(
        &self,
        reporter_id: u64,
        target_type: &str,
        target_id: &str,
        reason: &str,
        details: &str,
        now_ms: u64,
    ) -> Result<ReportRecord, UgcError> {
        if !UGC_REPORT_TARGETS.contains(&target_type) {
            return Err(UgcError::InvalidField(format!(
                "unknown target_type `{target_type}`"
            )));
        }
        if !UGC_REPORT_REASONS.contains(&reason) {
            return Err(UgcError::InvalidField(format!("unknown reason `{reason}`")));
        }
        let target_id = target_id.trim();
        if target_id.is_empty() || target_id.chars().count() > 96 {
            return Err(UgcError::InvalidField(
                "target_id must be 1..=96 characters".into(),
            ));
        }
        let details = details.trim();
        if details.chars().count() > UGC_MAX_REPORT_DETAILS_CHARS {
            return Err(UgcError::InvalidField(format!(
                "details exceed {UGC_MAX_REPORT_DETAILS_CHARS} characters"
            )));
        }
        if target_type == "asset" {
            let repo = self.repo.lock().expect("ugc repo lock");
            if repo.load_asset(target_id)?.is_none() {
                return Err(UgcError::NotFound(target_id.to_string()));
            }
        }
        let mut repo = self.repo.lock().expect("ugc repo lock");
        let existing = repo.list_reports()?.len();
        let digest = sha256_hex(
            format!("{reporter_id}|{target_type}|{target_id}|{reason}|{now_ms}|{details}")
                .as_bytes(),
        );
        let report = ReportRecord {
            report_id: format!("report:{}-{}", &digest[..10], existing + 1),
            reporter_id,
            target_type: target_type.to_string(),
            target_id: target_id.to_string(),
            reason: reason.to_string(),
            details: details.to_string(),
            status: "open".into(),
            created_at_ms: now_ms,
            handled_at_ms: None,
            action: None,
        };
        repo.insert_report(&report)?;
        Ok(report)
    }

    pub fn reports(&self) -> Result<Vec<ReportRecord>, UgcError> {
        let repo = self.repo.lock().expect("ugc repo lock");
        Ok(repo.list_reports()?)
    }

    pub fn review_tasks(&self) -> Result<Vec<ReviewTaskRecord>, UgcError> {
        let repo = self.repo.lock().expect("ugc repo lock");
        Ok(repo.list_review_tasks()?)
    }

    /// Persist one unlocked collection entry for a player (idempotent).
    pub fn unlock_collection(
        &self,
        player_id: u64,
        entry: &CollectionEntry,
    ) -> Result<bool, UgcError> {
        let mut repo = self.repo.lock().expect("ugc repo lock");
        repo.unlock_collection(player_id, entry)
            .map_err(|err| UgcError::Storage(err.to_string()))
    }

    pub fn list_collection(&self, player_id: u64) -> Result<Vec<CollectionEntry>, UgcError> {
        let repo = self.repo.lock().expect("ugc repo lock");
        repo.list_collection(player_id)
            .map_err(|err| UgcError::Storage(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
    ];

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mhqs-ugc-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn service(tag: &str) -> (UgcService, PathBuf) {
        let root = temp_root(tag);
        let service = UgcService::open_in_memory(&root).unwrap();
        (service, root)
    }

    #[test]
    fn upload_requires_review_and_only_approved_is_served() {
        let (service, root) = service("flow");
        let outcome = service
            .submit_and_scan(7, "banner.png", "image/png", PNG, "CC0-1.0", 1000)
            .unwrap();
        let asset_id = outcome.asset.asset_id.clone();
        assert_eq!(outcome.asset.status, AssetStatus::PendingReview);
        assert!(outcome.asset.storage_key.starts_with("scanning/"));
        assert!(service.manifest().unwrap().is_empty());
        assert!(matches!(
            service.fetch_approved(&asset_id),
            Err(UgcError::NotApproved { .. })
        ));

        let approved = service
            .review(&asset_id, true, "moderator", "clean", 2000)
            .unwrap();
        assert_eq!(approved.status, AssetStatus::Approved);
        assert!(approved.storage_key.starts_with("approved/"));
        let manifest = service.manifest().unwrap();
        assert_eq!(manifest.len(), 1);
        assert_eq!(manifest[0].asset_id, asset_id);
        assert_eq!(manifest[0].sha256, outcome.asset.sha256);
        let (_, bytes) = service.fetch_approved(&asset_id).unwrap();
        assert_eq!(bytes, PNG);

        let tasks = service.review_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].status, "decided");
        assert_eq!(tasks[0].reviewer.as_deref(), Some("moderator"));
        assert_eq!(tasks[0].decision.as_deref(), Some("approved"));

        // Takedown removes content from manifest and fetch.
        let taken = service
            .takedown(&asset_id, "copyright claim", 3000)
            .unwrap();
        assert_eq!(taken.status, AssetStatus::Takedown);
        assert!(taken.storage_key.starts_with("quarantine/"));
        assert!(service.manifest().unwrap().is_empty());
        assert_eq!(
            service.fetch_approved(&asset_id).unwrap_err(),
            UgcError::TakenDown(asset_id.clone())
        );
        assert!(!root
            .join("ugc/approved")
            .read_dir()
            .unwrap()
            .any(|e| e.is_ok()));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn format_size_dedupe_and_scan_rejections_are_enforced() {
        let (service, root) = service("reject");
        // SVG/HTML are not in the whitelist.
        assert!(matches!(
            service.submit_and_scan(1, "x.svg", "image/svg+xml", b"<svg/>", "CC0", 1),
            Err(UgcError::UnsupportedFormat(_))
        ));
        // Declared mime must match magic bytes.
        assert!(matches!(
            service.submit_and_scan(1, "fake.png", "image/png", b"<html></html>", "CC0", 1),
            Err(UgcError::ContentMismatch(_))
        ));
        // Oversized payloads are rejected.
        let mut huge = PNG.to_vec();
        huge.resize(UGC_MAX_BYTES + 1, 0);
        assert!(matches!(
            service.submit_and_scan(1, "huge.png", "image/png", &huge, "CC0", 1),
            Err(UgcError::TooLarge { .. })
        ));
        // Path traversal in names is rejected.
        assert!(matches!(
            service.submit_and_scan(1, "../evil.png", "image/png", PNG, "CC0", 1),
            Err(UgcError::InvalidField(_))
        ));
        // Duplicate content is deduped by hash.
        let first = service
            .submit_and_scan(1, "ok.png", "image/png", PNG, "CC0", 10)
            .unwrap();
        assert!(matches!(
            service.submit_and_scan(2, "copy.png", "image/png", PNG, "CC0", 11),
            Err(UgcError::HashConflict(id)) if id == first.asset.asset_id
        ));
        // Embedded script markers are quarantined and rejected automatically.
        let mut risky = PNG.to_vec();
        risky.extend_from_slice(b"<script>alert(1)</script>");
        let outcome = service
            .submit_and_scan(3, "risky.png", "image/png", &risky, "CC0", 20)
            .unwrap();
        assert_eq!(outcome.asset.status, AssetStatus::Rejected);
        assert!(outcome.asset.storage_key.starts_with("quarantine/"));
        assert!(outcome
            .asset
            .review_note
            .as_deref()
            .unwrap()
            .contains("embedded_script"));
        assert!(matches!(
            service.review(&outcome.asset.asset_id, true, "mod", "", 30),
            Err(UgcError::InvalidState(_))
        ));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn reports_and_collection_records_are_persisted() {
        let (service, root) = service("report");
        let outcome = service
            .submit_and_scan(7, "banner.png", "image/png", PNG, "CC0-1.0", 1000)
            .unwrap();
        let asset_id = outcome.asset.asset_id.clone();
        service.review(&asset_id, true, "mod", "", 1100).unwrap();
        let report = service
            .report(9, "asset", &asset_id, "copyright", "looks copied", 1200)
            .unwrap();
        assert_eq!(report.status, "open");
        assert_eq!(report.target_type, "asset");
        assert_eq!(service.reports().unwrap().len(), 1);
        assert!(matches!(
            service.report(9, "asset", &asset_id, "unknown", "", 1300),
            Err(UgcError::InvalidField(_))
        ));
        assert!(matches!(
            service.report(9, "asset", "asset:missing", "spam", "", 1300),
            Err(UgcError::NotFound(_))
        ));

        let entry = CollectionEntry {
            collection_type: "map".into(),
            target_id: "banquet_hall".into(),
            label: "长街宴宴会厅分区图".into(),
            source_ref: "join:banquet_hall".into(),
            unlocked_at_ms: 500,
        };
        assert!(service.unlock_collection(1, &entry).unwrap());
        assert!(!service.unlock_collection(1, &entry).unwrap());
        let entries = service.list_collection(1).unwrap();
        assert_eq!(entries, vec![entry]);
        assert!(service.list_collection(2).unwrap().is_empty());
        std::fs::remove_dir_all(root).ok();
    }
}
