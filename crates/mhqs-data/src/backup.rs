// SPDX-License-Identifier: Apache-2.0
//! SQLite backup, verification and restore-drill operations (M5).
//!
//! Backups use SQLite `VACUUM INTO` for a consistent snapshot, record
//! metadata in `backup_metadata`, and are verified by SHA-256 plus
//! `PRAGMA integrity_check`. Restore drills restore into a scratch copy and
//! re-open it through the normal migration path; a real restore replaces the
//! target database atomically after verification.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{DataError, SqliteRepository};

/// Minimum schema version a backup must contain to be considered usable.
pub const MIN_BACKUP_SCHEMA_VERSION: i64 = 3;
/// Backup scopes accepted by [`create_backup`].
pub const BACKUP_SCOPES: [&str; 2] = ["full", "ugc"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRecord {
    pub backup_id: String,
    pub scope: String,
    pub storage_key: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub created_at_ms: u64,
    pub verified_at_ms: Option<u64>,
    pub restore_drill_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupVerification {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub integrity: String,
    pub schema_version: i64,
    pub players: u64,
    pub recipes: u64,
    pub assets: u64,
    pub review_tasks: u64,
    pub reports: u64,
    pub collection_records: u64,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreDrillReport {
    pub backup_id: Option<String>,
    pub backup_sha256: String,
    pub schema_version: i64,
    pub assets: u64,
    pub collection_records: u64,
    pub ok: bool,
}

fn hash_file(path: &Path) -> Result<(String, u64), DataError> {
    let mut file = std::fs::File::open(path)
        .map_err(|err| DataError::Storage(format!("failed to open `{}`: {err}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|err| DataError::Storage(format!("failed to read backup: {err}")))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buf[..read]);
    }
    Ok((hex::encode(hasher.finalize()), size))
}

fn count_if_present(conn: &Connection, table: &str) -> Result<u64, DataError> {
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .map_err(|err| DataError::Storage(err.to_string()))?;
    if exists == 0 {
        return Ok(0);
    }
    let count: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
            row.get(0)
        })
        .map_err(|err| DataError::Storage(err.to_string()))?;
    Ok(count.max(0) as u64)
}

/// Verify a backup file's hash, SQLite integrity and record counts.
pub fn verify_backup(backup_path: &Path) -> Result<BackupVerification, DataError> {
    if !backup_path.is_file() {
        return Err(DataError::NotFound(format!(
            "backup file `{}`",
            backup_path.display()
        )));
    }
    let (sha256, size_bytes) = hash_file(backup_path)?;
    let conn = Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| DataError::Storage(format!("failed to open backup: {err}")))?;
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|err| DataError::Storage(format!("integrity check failed: {err}")))?;
    let has_migrations = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|err| DataError::Storage(err.to_string()))?
        > 0;
    let schema_version = if has_migrations {
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .map_err(|err| DataError::Storage(err.to_string()))?
    } else {
        0
    };
    let players = count_if_present(&conn, "players")?;
    let recipes = count_if_present(&conn, "recipes")?;
    let assets = count_if_present(&conn, "assets")?;
    let review_tasks = count_if_present(&conn, "review_tasks")?;
    let reports = count_if_present(&conn, "reports")?;
    let collection_records = count_if_present(&conn, "collection_records")?;
    let ok = integrity == "ok" && schema_version >= MIN_BACKUP_SCHEMA_VERSION;
    Ok(BackupVerification {
        path: backup_path.display().to_string(),
        sha256,
        size_bytes,
        integrity,
        schema_version,
        players,
        recipes,
        assets,
        review_tasks,
        reports,
        collection_records,
        ok,
    })
}

fn unique_backup_path(backup_dir: &Path, now_ms: u64) -> Result<(String, PathBuf), DataError> {
    std::fs::create_dir_all(backup_dir)
        .map_err(|err| DataError::Storage(format!("failed to create backup dir: {err}")))?;
    for seq in 0..10_000u32 {
        let name = format!("backup-{now_ms}-{seq}.sqlite3");
        let path = backup_dir.join(&name);
        if !path.exists() {
            return Ok((format!("backups/{name}"), path));
        }
    }
    Err(DataError::Storage(
        "unable to allocate a unique backup file name".into(),
    ))
}

/// Create a verified snapshot backup of the SQLite database at `db_path`.
pub fn create_backup(
    db_path: &Path,
    backup_dir: &Path,
    scope: &str,
    now_ms: u64,
) -> Result<BackupRecord, DataError> {
    if !BACKUP_SCOPES.contains(&scope) {
        return Err(DataError::Conflict(format!(
            "unknown backup scope `{scope}` (allowed: {})",
            BACKUP_SCOPES.join(", ")
        )));
    }
    if !db_path.is_file() {
        return Err(DataError::NotFound(format!(
            "database `{}`",
            db_path.display()
        )));
    }
    let repo = SqliteRepository::open(db_path)?;
    let (storage_key, dest) = unique_backup_path(backup_dir, now_ms)?;
    repo.vacuum_into(&dest)?;
    let verification = verify_backup(&dest)?;
    if !verification.ok {
        let _ = std::fs::remove_file(&dest);
        return Err(DataError::Storage(format!(
            "fresh backup failed verification: integrity={}, schema={}",
            verification.integrity, verification.schema_version
        )));
    }
    let record = BackupRecord {
        backup_id: format!(
            "backup:{now_ms}:{}",
            storage_key.rsplit('/').next().unwrap_or("")
        ),
        scope: scope.to_string(),
        storage_key,
        sha256: verification.sha256,
        size_bytes: verification.size_bytes,
        created_at_ms: now_ms,
        verified_at_ms: Some(now_ms),
        restore_drill_at_ms: None,
    };
    repo.insert_backup(&record)?;
    Ok(record)
}

/// Restore a backup into a scratch database, reopen it through the normal
/// migration path and report the restored table counts. The scratch copy is
/// removed afterwards; the target database is never modified.
pub fn restore_drill(
    backup_path: &Path,
    work_dir: &Path,
    backup_id: Option<&str>,
    now_ms: u64,
) -> Result<RestoreDrillReport, DataError> {
    let verification = verify_backup(backup_path)?;
    if !verification.ok {
        return Err(DataError::Storage(format!(
            "backup failed verification: integrity={}, schema={}",
            verification.integrity, verification.schema_version
        )));
    }
    std::fs::create_dir_all(work_dir)
        .map_err(|err| DataError::Storage(format!("failed to create drill dir: {err}")))?;
    let scratch = work_dir.join(format!("restore-drill-{now_ms}.sqlite3"));
    let _ = std::fs::remove_file(&scratch);
    std::fs::copy(backup_path, &scratch)
        .map_err(|err| DataError::Storage(format!("failed to copy backup: {err}")))?;
    // Opening runs migrations (older backups are upgraded in the scratch copy).
    let opened = SqliteRepository::open(&scratch);
    let reopened = match opened {
        Ok(repo) => repo.schema_version(),
        Err(err) => {
            cleanup_scratch(&scratch);
            return Err(err);
        }
    };
    let after = verify_backup(&scratch);
    cleanup_scratch(&scratch);
    let after = after?;
    let schema_version = reopened?;
    let ok = after.ok && after.assets == verification.assets;
    Ok(RestoreDrillReport {
        backup_id: backup_id.map(str::to_string),
        backup_sha256: verification.sha256,
        schema_version,
        assets: after.assets,
        collection_records: after.collection_records,
        ok,
    })
}

fn cleanup_scratch(scratch: &Path) {
    let _ = std::fs::remove_file(scratch);
    for suffix in ["-wal", "-shm"] {
        let mut name = scratch.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

/// Replace `target_db` with the verified backup contents. The copy is written
/// next to the target and renamed into place so a crash cannot leave a
/// half-written database.
pub fn restore_backup(
    backup_path: &Path,
    target_db: &Path,
    now_ms: u64,
) -> Result<BackupVerification, DataError> {
    let before = verify_backup(backup_path)?;
    if !before.ok {
        return Err(DataError::Storage(format!(
            "backup failed verification: integrity={}, schema={}",
            before.integrity, before.schema_version
        )));
    }
    if let Some(parent) = target_db.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| {
                DataError::Storage(format!("failed to create restore target dir: {err}"))
            })?;
        }
    }
    let mut tmp_name = target_db.as_os_str().to_os_string();
    tmp_name.push(format!(".restore-{now_ms}.tmp"));
    let tmp = PathBuf::from(tmp_name);
    let mut src = std::fs::File::open(backup_path)
        .map_err(|err| DataError::Storage(format!("failed to open backup: {err}")))?;
    let mut dst = std::fs::File::create(&tmp)
        .map_err(|err| DataError::Storage(format!("failed to create restore temp: {err}")))?;
    std::io::copy(&mut src, &mut dst)
        .map_err(|err| DataError::Storage(format!("failed to copy backup: {err}")))?;
    dst.flush()
        .map_err(|err| DataError::Storage(format!("failed to flush restore temp: {err}")))?;
    drop(dst);
    let copied = verify_backup(&tmp)?;
    if !copied.ok || copied.sha256 != before.sha256 {
        let _ = std::fs::remove_file(&tmp);
        return Err(DataError::Storage(
            "restored copy failed verification".into(),
        ));
    }
    for suffix in ["-wal", "-shm"] {
        let mut name = target_db.as_os_str().to_os_string();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
    if target_db.exists() {
        std::fs::remove_file(target_db).map_err(|err| {
            DataError::Storage(format!("failed to replace target database: {err}"))
        })?;
    }
    std::fs::rename(&tmp, target_db)
        .map_err(|err| DataError::Storage(format!("failed to move restored database: {err}")))?;
    // Reopen through the migration path so older backups are usable.
    drop(SqliteRepository::open(target_db)?);
    verify_backup(target_db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UgcService;
    use mhqs_game::CollectionEntry;

    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
    ];

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mhqs-backup-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_ugc(root: &Path, db_path: &Path) {
        let service = UgcService::open(root, db_path).unwrap();
        let outcome = service
            .submit_and_scan(7, "dish.png", "image/png", PNG, "self-authored", 1_000)
            .unwrap();
        service
            .review(&outcome.asset.asset_id, true, "mod", "ok", 2_000)
            .unwrap();
        service
            .unlock_collection(
                7,
                &CollectionEntry {
                    collection_type: "recipe".into(),
                    target_id: "recipe:cabbage".into(),
                    label: "清炒白菜".into(),
                    source_ref: "interact:plated".into(),
                    unlocked_at_ms: 2_500,
                },
            )
            .unwrap();
    }

    #[test]
    fn backup_verify_restore_drill_and_restore_roundtrip() {
        let dir = temp_dir("flow");
        let db = dir.join("data/ugc.sqlite3");
        seed_ugc(&dir.join("data"), &db);

        let backups = dir.join("backups");
        let record = create_backup(&db, &backups, "full", 10_000).unwrap();
        assert_eq!(record.scope, "full");
        assert_eq!(record.sha256.len(), 64);
        assert!(record.size_bytes > 0);
        assert!(record.verified_at_ms.is_some());
        assert_eq!(record.restore_drill_at_ms, None);
        let backup_file = dir.join(&record.storage_key);
        assert!(backup_file.is_file());

        let verification = verify_backup(&backup_file).unwrap();
        assert!(verification.ok);
        assert_eq!(verification.integrity, "ok");
        assert_eq!(verification.schema_version, crate::CURRENT_SCHEMA_VERSION);
        assert_eq!(verification.assets, 1);
        assert_eq!(verification.collection_records, 1);
        assert_eq!(verification.sha256, record.sha256);

        let drill = restore_drill(
            &backup_file,
            &dir.join("drill"),
            Some(&record.backup_id),
            11_000,
        )
        .unwrap();
        assert!(drill.ok);
        assert_eq!(drill.schema_version, crate::CURRENT_SCHEMA_VERSION);
        assert_eq!(drill.assets, 1);
        assert_eq!(drill.collection_records, 1);
        assert_eq!(drill.backup_sha256, record.sha256);

        // Mutate the live database after the backup, then restore.
        {
            let service = UgcService::open(dir.join("data"), &db).unwrap();
            service
                .unlock_collection(
                    9,
                    &CollectionEntry {
                        collection_type: "skin".into(),
                        target_id: "chef_jade".into(),
                        label: "青玉厨衣".into(),
                        source_ref: "banquet:open".into(),
                        unlocked_at_ms: 12_000,
                    },
                )
                .unwrap();
        }
        let before_restore = verify_backup(&db).unwrap();
        assert_eq!(before_restore.collection_records, 2);

        let restored = restore_backup(&backup_file, &db, 13_000).unwrap();
        assert!(restored.ok);
        assert_eq!(restored.assets, 1);
        assert_eq!(restored.collection_records, 1);

        // Metadata writes after the backup are functional again after restore.
        let repo = SqliteRepository::open(&db).unwrap();
        assert_eq!(repo.load_backup(&record.backup_id).unwrap(), None);
        assert!(repo.list_backups().unwrap().is_empty());
        repo.insert_backup(&record).unwrap();
        repo.mark_restore_drill(&record.backup_id, 14_000).unwrap();
        let stored = repo.load_backup(&record.backup_id).unwrap().unwrap();
        assert_eq!(stored.restore_drill_at_ms, Some(14_000));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_or_missing_backups_are_rejected() {
        let dir = temp_dir("corrupt");
        let db = dir.join("data/ugc.sqlite3");
        seed_ugc(&dir.join("data"), &db);
        let record = create_backup(&db, &dir.join("backups"), "full", 20_000).unwrap();
        let backup_file = dir.join(&record.storage_key);

        assert!(matches!(
            verify_backup(&dir.join("missing.sqlite3")),
            Err(DataError::NotFound(_))
        ));
        assert!(matches!(
            create_backup(&db, &dir.join("backups"), "weird", 20_001),
            Err(DataError::Conflict(_))
        ));

        let mut bytes = std::fs::read(&backup_file).unwrap();
        bytes[0] ^= 0xFF;
        std::fs::write(&backup_file, &bytes).unwrap();
        let verification = verify_backup(&backup_file);
        assert!(verification.is_err() || !verification.as_ref().unwrap().ok);
        assert!(restore_backup(&backup_file, &db, 20_002).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
