// SPDX-License-Identifier: Apache-2.0
//! SQLite MVP persistence adapter (rusqlite, bundled SQLite).
//!
//! * versioned migrations tracked in `schema_migrations` (clearly checked for
//!   checksum tampering and newer-than-supported schema versions);
//! * descriptive tables only — no score, rating, ranking or achievement data;
//! * same [`Repository`] semantics as [`crate::MemoryRepository`].

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::backup::BackupRecord;
use crate::ugc::{AssetRecord, AssetStatus, ReportRecord, ReviewTaskRecord};
use crate::{DataError, PlayerProfile, RecipeRecord, Repository, RoundRecord};
use mhqs_game::CollectionEntry;

/// One forward-only schema migration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Ordered schema migrations for the MVP database.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_descriptive_schema",
        sql: "\
CREATE TABLE players (
    id TEXT PRIMARY KEY NOT NULL,
    display_name TEXT NOT NULL,
    studio TEXT,
    created_tick INTEGER NOT NULL CHECK (created_tick >= 0)
);
CREATE TABLE recipes (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    ingredients TEXT NOT NULL,
    tags TEXT NOT NULL,
    description TEXT NOT NULL,
    first_cooked_tick INTEGER NOT NULL CHECK (first_cooked_tick >= 0)
);
CREATE TABLE rounds (
    id TEXT PRIMARY KEY NOT NULL,
    map_id TEXT NOT NULL,
    started_tick INTEGER NOT NULL CHECK (started_tick >= 0),
    ended_tick INTEGER NOT NULL CHECK (ended_tick >= started_tick),
    participants TEXT NOT NULL,
    dishes_served TEXT NOT NULL,
    atmosphere_events TEXT NOT NULL,
    summary TEXT NOT NULL
);",
    },
    Migration {
        version: 2,
        name: "descriptive_query_indexes",
        sql: "\
CREATE INDEX idx_recipes_first_cooked_tick ON recipes(first_cooked_tick);
CREATE INDEX idx_rounds_started_tick ON rounds(started_tick);",
    },
    Migration {
        version: 3,
        name: "ugc_review_reports_collection",
        sql: "\
CREATE TABLE assets (
    asset_id TEXT PRIMARY KEY NOT NULL,
    owner_id INTEGER NOT NULL,
    file_name TEXT NOT NULL,
    mime TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    sha256 TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL CHECK (status IN ('pending','scanning','pending_review','approved','rejected','takedown')),
    license_statement TEXT NOT NULL,
    storage_key TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    review_note TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE review_tasks (
    task_id TEXT PRIMARY KEY NOT NULL,
    asset_id TEXT NOT NULL REFERENCES assets(asset_id),
    status TEXT NOT NULL,
    risk_flags TEXT NOT NULL,
    reviewer TEXT,
    decision TEXT,
    notes TEXT,
    created_at_ms INTEGER NOT NULL,
    decided_at_ms INTEGER
);
CREATE TABLE reports (
    report_id TEXT PRIMARY KEY NOT NULL,
    reporter_id INTEGER NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    details TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    handled_at_ms INTEGER,
    action TEXT
);
CREATE TABLE collection_records (
    player_id INTEGER NOT NULL,
    collection_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    label TEXT NOT NULL,
    source_ref TEXT NOT NULL,
    unlocked_at_ms INTEGER NOT NULL,
    PRIMARY KEY (player_id, collection_type, target_id)
);
CREATE INDEX idx_assets_status ON assets(status);
CREATE INDEX idx_reports_target ON reports(target_type, target_id);
CREATE INDEX idx_collection_player ON collection_records(player_id);",
    },
    Migration {
        version: 4,
        name: "backup_metadata",
        sql: "\
CREATE TABLE backup_metadata (
    backup_id TEXT PRIMARY KEY NOT NULL,
    scope TEXT NOT NULL,
    storage_key TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    created_at_ms INTEGER NOT NULL,
    verified_at_ms INTEGER,
    restore_drill_at_ms INTEGER
);
CREATE INDEX idx_backup_created ON backup_metadata(created_at_ms);",
    },
];

/// Highest migration version supported by this build.
pub const CURRENT_SCHEMA_VERSION: i64 = 4;

/// A row of `schema_migrations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedMigration {
    pub version: i64,
    pub name: String,
    pub checksum: String,
    pub applied_at: String,
}

fn storage(err: impl std::fmt::Display) -> DataError {
    DataError::Storage(err.to_string())
}

fn migration_checksum(migration: &Migration) -> String {
    let mut hasher = Sha256::new();
    hasher.update(migration.version.to_string().as_bytes());
    hasher.update(b"|");
    hasher.update(migration.name.as_bytes());
    hasher.update(b"|");
    hasher.update(migration.sql.as_bytes());
    hex::encode(hasher.finalize())
}

fn tick_to_i64(kind: &str, field: &str, tick: u64) -> Result<i64, DataError> {
    i64::try_from(tick)
        .map_err(|_| DataError::Conflict(format!("{kind} field `{field}` is out of SQLite range")))
}

fn tick_from_i64(kind: &str, field: &str, tick: i64) -> Result<u64, DataError> {
    u64::try_from(tick)
        .map_err(|_| DataError::Storage(format!("{kind} field `{field}` is negative: {tick}")))
}

fn encode_list(kind: &str, field: &str, values: &[String]) -> Result<String, DataError> {
    serde_json::to_string(values)
        .map_err(|e| DataError::Storage(format!("failed to encode {kind}.{field}: {e}")))
}

fn decode_list(kind: &str, id: &str, field: &str, raw: &str) -> Result<Vec<String>, DataError> {
    serde_json::from_str(raw)
        .map_err(|e| DataError::Storage(format!("corrupt {kind}.{field} for `{id}`: {e}")))
}

type RecipeRow = (String, String, String, String, String, i64);
type RoundRow = (String, String, i64, i64, String, String, String, String);
type ProfileRow = (String, String, Option<String>, i64);

fn decode_recipe(row: RecipeRow) -> Result<RecipeRecord, DataError> {
    let (id, name, ingredients, tags, description, first_cooked_tick) = row;
    Ok(RecipeRecord {
        ingredients: decode_list("recipe", &id, "ingredients", &ingredients)?,
        tags: decode_list("recipe", &id, "tags", &tags)?,
        first_cooked_tick: tick_from_i64("recipe", "first_cooked_tick", first_cooked_tick)?,
        id,
        name,
        description,
    })
}

fn decode_round(row: RoundRow) -> Result<RoundRecord, DataError> {
    let (
        id,
        map_id,
        started_tick,
        ended_tick,
        participants,
        dishes_served,
        atmosphere_events,
        summary,
    ) = row;
    Ok(RoundRecord {
        participants: decode_list("round", &id, "participants", &participants)?,
        dishes_served: decode_list("round", &id, "dishes_served", &dishes_served)?,
        atmosphere_events: decode_list("round", &id, "atmosphere_events", &atmosphere_events)?,
        started_tick: tick_from_i64("round", "started_tick", started_tick)?,
        ended_tick: tick_from_i64("round", "ended_tick", ended_tick)?,
        id,
        map_id,
        summary,
    })
}

/// SQLite-backed repository. Use [`Self::open`] for a file database or
/// [`Self::open_in_memory`] for tests.
pub struct SqliteRepository {
    conn: Connection,
}

impl SqliteRepository {
    /// Open (creating parent directories if needed) and migrate a database file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DataError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    DataError::Storage(format!(
                        "failed to create database directory `{}`: {e}",
                        parent.display()
                    ))
                })?;
            }
        }
        let conn = Connection::open(path).map_err(storage)?;
        Self::from_connection(conn, true)
    }

    /// Open a private in-memory database (used by tests).
    pub fn open_in_memory() -> Result<Self, DataError> {
        let conn = Connection::open_in_memory().map_err(storage)?;
        Self::from_connection(conn, false)
    }

    fn from_connection(mut conn: Connection, file_backed: bool) -> Result<Self, DataError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(storage)?;
        if file_backed {
            let _mode: String = conn
                .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
                .map_err(storage)?;
            conn.execute_batch("PRAGMA synchronous = NORMAL;")
                .map_err(storage)?;
        }
        Self::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    fn migrate(conn: &mut Connection) -> Result<(), DataError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                checksum TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )
        .map_err(storage)?;

        let applied: Vec<(i64, String, String)> = {
            let mut stmt = conn
                .prepare("SELECT version, name, checksum FROM schema_migrations ORDER BY version")
                .map_err(storage)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(storage)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage)?
        };

        for (version, name, checksum) in &applied {
            let Some(known) = MIGRATIONS.iter().find(|m| m.version == *version) else {
                return Err(DataError::Storage(format!(
                    "database schema migration version {version} is unknown to this build (supported up to {CURRENT_SCHEMA_VERSION})"
                )));
            };
            if known.name != name {
                return Err(DataError::Storage(format!(
                    "migration {version} name mismatch: recorded `{name}`, expected `{}`",
                    known.name
                )));
            }
            let expected = migration_checksum(known);
            if &expected != checksum {
                return Err(DataError::Storage(format!(
                    "migration {version} checksum mismatch: recorded `{checksum}`, expected `{expected}`"
                )));
            }
        }

        for migration in MIGRATIONS {
            if applied
                .iter()
                .any(|(version, _, _)| *version == migration.version)
            {
                continue;
            }
            let tx = conn.transaction().map_err(storage)?;
            tx.execute_batch(migration.sql).map_err(storage)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, name, checksum, applied_at)
                 VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
                params![
                    migration.version,
                    migration.name,
                    migration_checksum(migration)
                ],
            )
            .map_err(storage)?;
            tx.commit().map_err(storage)?;
        }
        Ok(())
    }

    /// Highest applied migration version (0 for an empty database).
    pub fn schema_version(&self) -> Result<i64, DataError> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    /// All applied migrations in version order.
    pub fn applied_migrations(&self) -> Result<Vec<AppliedMigration>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT version, name, checksum, applied_at
                 FROM schema_migrations ORDER BY version",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AppliedMigration {
                    version: row.get(0)?,
                    name: row.get(1)?,
                    checksum: row.get(2)?,
                    applied_at: row.get(3)?,
                })
            })
            .map_err(storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage)
    }

    pub fn recipe_count(&self) -> Result<usize, DataError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM recipes", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .map_err(storage)
    }

    pub fn round_count(&self) -> Result<usize, DataError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM rounds", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .map_err(storage)
    }

    // -----------------------------------------------------------------
    // M4: asset metadata, review tasks, reports and collection records.
    // -----------------------------------------------------------------

    pub fn insert_asset(&mut self, asset: &AssetRecord) -> Result<(), DataError> {
        let size_bytes = i64::try_from(asset.size_bytes)
            .map_err(|_| DataError::Conflict("asset size_bytes out of range".into()))?;
        self.conn
            .execute(
                "INSERT INTO assets (
                    asset_id, owner_id, file_name, mime, size_bytes, sha256, status,
                    license_statement, storage_key, version, review_note, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    &asset.asset_id,
                    asset.owner_id as i64,
                    &asset.file_name,
                    &asset.mime,
                    size_bytes,
                    &asset.sha256,
                    asset.status.as_str(),
                    &asset.license_statement,
                    &asset.storage_key,
                    asset.version as i64,
                    &asset.review_note,
                    asset.created_at_ms as i64,
                    asset.updated_at_ms as i64
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn update_asset(&mut self, asset: &AssetRecord) -> Result<(), DataError> {
        let changed = self
            .conn
            .execute(
                "UPDATE assets SET
                    status = ?2, storage_key = ?3, version = ?4, review_note = ?5, updated_at_ms = ?6
                 WHERE asset_id = ?1",
                params![
                    &asset.asset_id,
                    asset.status.as_str(),
                    &asset.storage_key,
                    asset.version as i64,
                    &asset.review_note,
                    asset.updated_at_ms as i64
                ],
            )
            .map_err(storage)?;
        if changed == 0 {
            return Err(DataError::NotFound(asset.asset_id.clone()));
        }
        Ok(())
    }

    pub fn load_asset(&self, asset_id: &str) -> Result<Option<AssetRecord>, DataError> {
        let row = self
            .conn
            .query_row(
                "SELECT asset_id, owner_id, file_name, mime, size_bytes, sha256, status,
                        license_statement, storage_key, version, review_note, created_at_ms, updated_at_ms
                 FROM assets WHERE asset_id = ?1",
                params![asset_id],
                map_asset_row,
            )
            .optional()
            .map_err(storage)?;
        row.map(decode_asset).transpose()
    }

    pub fn find_asset_by_hash(&self, sha256: &str) -> Result<Option<AssetRecord>, DataError> {
        let row = self
            .conn
            .query_row(
                "SELECT asset_id, owner_id, file_name, mime, size_bytes, sha256, status,
                        license_statement, storage_key, version, review_note, created_at_ms, updated_at_ms
                 FROM assets WHERE sha256 = ?1",
                params![sha256],
                map_asset_row,
            )
            .optional()
            .map_err(storage)?;
        row.map(decode_asset).transpose()
    }

    pub fn list_assets_by_status(
        &self,
        status: AssetStatus,
    ) -> Result<Vec<AssetRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT asset_id, owner_id, file_name, mime, size_bytes, sha256, status,
                        license_statement, storage_key, version, review_note, created_at_ms, updated_at_ms
                 FROM assets WHERE status = ?1 ORDER BY asset_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map(params![status.as_str()], map_asset_row)
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_asset(row.map_err(storage)?)?);
        }
        Ok(out)
    }

    pub fn asset_count(&self) -> Result<usize, DataError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM assets", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|count| count as usize)
            .map_err(storage)
    }

    pub fn insert_review_task(&mut self, task: &ReviewTaskRecord) -> Result<(), DataError> {
        let flags = encode_list("review_task", "risk_flags", &task.risk_flags)?;
        self.conn
            .execute(
                "INSERT INTO review_tasks (
                    task_id, asset_id, status, risk_flags, reviewer, decision, notes,
                    created_at_ms, decided_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    &task.task_id,
                    &task.asset_id,
                    &task.status,
                    flags,
                    &task.reviewer,
                    &task.decision,
                    &task.notes,
                    task.created_at_ms as i64,
                    task.decided_at_ms.map(|v| v as i64)
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn update_review_task(&mut self, task: &ReviewTaskRecord) -> Result<(), DataError> {
        let flags = encode_list("review_task", "risk_flags", &task.risk_flags)?;
        let changed = self
            .conn
            .execute(
                "UPDATE review_tasks SET
                    status = ?2, risk_flags = ?3, reviewer = ?4, decision = ?5, notes = ?6,
                    decided_at_ms = ?7
                 WHERE task_id = ?1",
                params![
                    &task.task_id,
                    &task.status,
                    flags,
                    &task.reviewer,
                    &task.decision,
                    &task.notes,
                    task.decided_at_ms.map(|v| v as i64)
                ],
            )
            .map_err(storage)?;
        if changed == 0 {
            return Err(DataError::NotFound(task.task_id.clone()));
        }
        Ok(())
    }

    pub fn list_review_tasks_for_asset(
        &self,
        asset_id: &str,
    ) -> Result<Vec<ReviewTaskRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, asset_id, status, risk_flags, reviewer, decision, notes,
                        created_at_ms, decided_at_ms
                 FROM review_tasks WHERE asset_id = ?1 ORDER BY task_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map(params![asset_id], map_review_task_row)
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_review_task(row.map_err(storage)?)?);
        }
        Ok(out)
    }

    pub fn list_review_tasks(&self) -> Result<Vec<ReviewTaskRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, asset_id, status, risk_flags, reviewer, decision, notes,
                        created_at_ms, decided_at_ms
                 FROM review_tasks ORDER BY task_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt.query_map([], map_review_task_row).map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_review_task(row.map_err(storage)?)?);
        }
        Ok(out)
    }

    pub fn insert_report(&mut self, report: &ReportRecord) -> Result<(), DataError> {
        self.conn
            .execute(
                "INSERT INTO reports (
                    report_id, reporter_id, target_type, target_id, reason, details, status,
                    created_at_ms, handled_at_ms, action
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    &report.report_id,
                    report.reporter_id as i64,
                    &report.target_type,
                    &report.target_id,
                    &report.reason,
                    &report.details,
                    &report.status,
                    report.created_at_ms as i64,
                    report.handled_at_ms.map(|v| v as i64),
                    &report.action
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn list_reports(&self) -> Result<Vec<ReportRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT report_id, reporter_id, target_type, target_id, reason, details, status,
                        created_at_ms, handled_at_ms, action
                 FROM reports ORDER BY created_at_ms ASC, report_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                ))
            })
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            let (
                report_id,
                reporter_id,
                target_type,
                target_id,
                reason,
                details,
                status,
                created_at_ms,
                handled_at_ms,
                action,
            ) = row.map_err(storage)?;
            out.push(ReportRecord {
                report_id,
                reporter_id: tick_from_i64("report", "reporter_id", reporter_id)?,
                target_type,
                target_id,
                reason,
                details,
                status,
                created_at_ms: tick_from_i64("report", "created_at_ms", created_at_ms)?,
                handled_at_ms: handled_at_ms
                    .map(|v| tick_from_i64("report", "handled_at_ms", v))
                    .transpose()?,
                action,
            });
        }
        Ok(out)
    }

    /// Insert one unlocked collection entry; returns `true` when newly inserted.
    pub fn unlock_collection(
        &mut self,
        player_id: u64,
        entry: &CollectionEntry,
    ) -> Result<bool, DataError> {
        entry
            .validate()
            .map_err(|err| DataError::Conflict(err.to_string()))?;
        let pid = tick_to_i64("collection", "player_id", player_id)?;
        let at = tick_to_i64("collection", "unlocked_at_ms", entry.unlocked_at_ms)?;
        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO collection_records
                    (player_id, collection_type, target_id, label, source_ref, unlocked_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    pid,
                    &entry.collection_type,
                    &entry.target_id,
                    &entry.label,
                    &entry.source_ref,
                    at
                ],
            )
            .map_err(storage)?;
        Ok(inserted > 0)
    }

    pub fn list_collection(&self, player_id: u64) -> Result<Vec<CollectionEntry>, DataError> {
        let pid = tick_to_i64("collection", "player_id", player_id)?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT collection_type, target_id, label, source_ref, unlocked_at_ms
                 FROM collection_records WHERE player_id = ?1
                 ORDER BY collection_type ASC, target_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map(params![pid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            let (collection_type, target_id, label, source_ref, unlocked_at_ms) =
                row.map_err(storage)?;
            out.push(CollectionEntry {
                collection_type,
                target_id,
                label,
                source_ref,
                unlocked_at_ms: tick_from_i64("collection", "unlocked_at_ms", unlocked_at_ms)?,
            });
        }
        Ok(out)
    }

    /// Write a consistent snapshot of this database to `dest` (SQLite
    /// `VACUUM INTO`). The destination must not exist.
    pub fn vacuum_into(&self, dest: &Path) -> Result<(), DataError> {
        if dest.exists() {
            return Err(DataError::Conflict(format!(
                "backup destination already exists: {}",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    DataError::Storage(format!("failed to create backup directory: {e}"))
                })?;
            }
        }
        let dest_str = dest
            .to_str()
            .ok_or_else(|| DataError::Conflict("backup path is not valid UTF-8".into()))?;
        self.conn
            .execute("VACUUM INTO ?1", params![dest_str])
            .map_err(storage)?;
        Ok(())
    }

    pub fn insert_backup(&self, record: &BackupRecord) -> Result<(), DataError> {
        self.conn
            .execute(
                "INSERT INTO backup_metadata
                 (backup_id, scope, storage_key, sha256, size_bytes, created_at_ms,
                  verified_at_ms, restore_drill_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    record.backup_id,
                    record.scope,
                    record.storage_key,
                    record.sha256,
                    record.size_bytes as i64,
                    record.created_at_ms as i64,
                    record.verified_at_ms.map(|v| v as i64),
                    record.restore_drill_at_ms.map(|v| v as i64),
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn load_backup(&self, backup_id: &str) -> Result<Option<BackupRecord>, DataError> {
        self.conn
            .query_row(
                "SELECT backup_id, scope, storage_key, sha256, size_bytes, created_at_ms,
                        verified_at_ms, restore_drill_at_ms
                 FROM backup_metadata WHERE backup_id = ?1",
                params![backup_id],
                decode_backup_row,
            )
            .optional()
            .map_err(storage)?
            .transpose()
    }

    pub fn list_backups(&self) -> Result<Vec<BackupRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT backup_id, scope, storage_key, sha256, size_bytes, created_at_ms,
                        verified_at_ms, restore_drill_at_ms
                 FROM backup_metadata ORDER BY created_at_ms ASC, backup_id ASC",
            )
            .map_err(storage)?;
        let rows = stmt.query_map([], decode_backup_row).map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(storage)??);
        }
        Ok(out)
    }

    pub fn mark_backup_verified(&self, backup_id: &str, now_ms: u64) -> Result<(), DataError> {
        let updated = self
            .conn
            .execute(
                "UPDATE backup_metadata SET verified_at_ms = ?1 WHERE backup_id = ?2",
                params![now_ms as i64, backup_id],
            )
            .map_err(storage)?;
        if updated == 0 {
            return Err(DataError::NotFound(format!("backup `{backup_id}`")));
        }
        Ok(())
    }

    pub fn mark_restore_drill(&self, backup_id: &str, now_ms: u64) -> Result<(), DataError> {
        let updated = self
            .conn
            .execute(
                "UPDATE backup_metadata SET restore_drill_at_ms = ?1 WHERE backup_id = ?2",
                params![now_ms as i64, backup_id],
            )
            .map_err(storage)?;
        if updated == 0 {
            return Err(DataError::NotFound(format!("backup `{backup_id}`")));
        }
        Ok(())
    }
}

fn decode_backup_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<BackupRecord, DataError>> {
    let backup_id: String = row.get(0)?;
    let scope: String = row.get(1)?;
    let storage_key: String = row.get(2)?;
    let sha256: String = row.get(3)?;
    let size_bytes: i64 = row.get(4)?;
    let created_at_ms: i64 = row.get(5)?;
    let verified_at_ms: Option<i64> = row.get(6)?;
    let restore_drill_at_ms: Option<i64> = row.get(7)?;
    Ok((|| {
        Ok(BackupRecord {
            backup_id,
            scope,
            storage_key,
            sha256,
            size_bytes: u64::try_from(size_bytes)
                .map_err(|_| DataError::Storage("backup size_bytes out of range".into()))?,
            created_at_ms: u64::try_from(created_at_ms)
                .map_err(|_| DataError::Storage("backup created_at_ms out of range".into()))?,
            verified_at_ms: verified_at_ms
                .map(|v| {
                    u64::try_from(v).map_err(|_| {
                        DataError::Storage("backup verified_at_ms out of range".into())
                    })
                })
                .transpose()?,
            restore_drill_at_ms: restore_drill_at_ms
                .map(|v| {
                    u64::try_from(v).map_err(|_| {
                        DataError::Storage("backup restore_drill_at_ms out of range".into())
                    })
                })
                .transpose()?,
        })
    })())
}

type AssetRow = (
    String,
    i64,
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    i64,
    i64,
);

fn map_asset_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AssetRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
    ))
}

fn decode_asset(row: AssetRow) -> Result<AssetRecord, DataError> {
    let (
        asset_id,
        owner_id,
        file_name,
        mime,
        size_bytes,
        sha256,
        status,
        license_statement,
        storage_key,
        version,
        review_note,
        created_at_ms,
        updated_at_ms,
    ) = row;
    let status = AssetStatus::parse(&status)
        .ok_or_else(|| DataError::Storage(format!("corrupt asset status `{status}`")))?;
    Ok(AssetRecord {
        asset_id,
        owner_id: tick_from_i64("asset", "owner_id", owner_id)?,
        file_name,
        mime,
        size_bytes: usize::try_from(size_bytes)
            .map_err(|_| DataError::Storage(format!("negative asset size {size_bytes}")))?,
        sha256,
        status,
        license_statement,
        storage_key,
        version: u32::try_from(version)
            .map_err(|_| DataError::Storage(format!("invalid asset version {version}")))?,
        review_note,
        created_at_ms: tick_from_i64("asset", "created_at_ms", created_at_ms)?,
        updated_at_ms: tick_from_i64("asset", "updated_at_ms", updated_at_ms)?,
    })
}

type ReviewTaskRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    Option<i64>,
);

fn map_review_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewTaskRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

fn decode_review_task(row: ReviewTaskRow) -> Result<ReviewTaskRecord, DataError> {
    let (
        task_id,
        asset_id,
        status,
        risk_flags,
        reviewer,
        decision,
        notes,
        created_at_ms,
        decided_at_ms,
    ) = row;
    let flags = decode_list("review_task", &task_id, "risk_flags", &risk_flags)?;
    Ok(ReviewTaskRecord {
        task_id,
        asset_id,
        status,
        risk_flags: flags,
        reviewer,
        decision,
        notes,
        created_at_ms: tick_from_i64("review_task", "created_at_ms", created_at_ms)?,
        decided_at_ms: decided_at_ms
            .map(|v| tick_from_i64("review_task", "decided_at_ms", v))
            .transpose()?,
    })
}

impl Repository for SqliteRepository {
    fn save_profile(&mut self, profile: PlayerProfile) -> Result<(), DataError> {
        profile.validate()?;
        let created_tick = tick_to_i64("profile", "created_tick", profile.created_tick)?;
        self.conn
            .execute(
                "INSERT INTO players (id, display_name, studio, created_tick)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                    display_name = excluded.display_name,
                    studio = excluded.studio,
                    created_tick = excluded.created_tick",
                params![
                    &profile.id,
                    &profile.display_name,
                    &profile.studio,
                    created_tick
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn load_profile(&self, id: &str) -> Result<Option<PlayerProfile>, DataError> {
        let row: Option<ProfileRow> = self
            .conn
            .query_row(
                "SELECT id, display_name, studio, created_tick FROM players WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(storage)?;
        match row {
            Some((id, display_name, studio, created_tick)) => Ok(Some(PlayerProfile {
                id,
                display_name,
                studio,
                created_tick: tick_from_i64("profile", "created_tick", created_tick)?,
            })),
            None => Ok(None),
        }
    }

    fn record_recipe(&mut self, record: RecipeRecord) -> Result<(), DataError> {
        record.validate()?;
        let ingredients = encode_list("recipe", "ingredients", &record.ingredients)?;
        let tags = encode_list("recipe", "tags", &record.tags)?;
        let first_cooked_tick =
            tick_to_i64("recipe", "first_cooked_tick", record.first_cooked_tick)?;
        self.conn
            .execute(
                "INSERT INTO recipes (id, name, ingredients, tags, description, first_cooked_tick)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    ingredients = excluded.ingredients,
                    tags = excluded.tags,
                    description = excluded.description,
                    first_cooked_tick = MIN(recipes.first_cooked_tick, excluded.first_cooked_tick)",
                params![
                    &record.id,
                    &record.name,
                    ingredients,
                    tags,
                    &record.description,
                    first_cooked_tick
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn load_recipe(&self, id: &str) -> Result<Option<RecipeRecord>, DataError> {
        let row: Option<RecipeRow> = self
            .conn
            .query_row(
                "SELECT id, name, ingredients, tags, description, first_cooked_tick
                 FROM recipes WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(storage)?;
        row.map(decode_recipe).transpose()
    }

    fn list_recipes(&self) -> Result<Vec<RecipeRecord>, DataError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, name, ingredients, tags, description, first_cooked_tick
                 FROM recipes ORDER BY first_cooked_tick ASC, id ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .map_err(storage)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_recipe(row.map_err(storage)?)?);
        }
        Ok(out)
    }

    fn save_round(&mut self, record: RoundRecord) -> Result<(), DataError> {
        record.validate()?;
        let started_tick = tick_to_i64("round", "started_tick", record.started_tick)?;
        let ended_tick = tick_to_i64("round", "ended_tick", record.ended_tick)?;
        self.conn
            .execute(
                "INSERT INTO rounds (id, map_id, started_tick, ended_tick, participants,
                                     dishes_served, atmosphere_events, summary)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                    map_id = excluded.map_id,
                    started_tick = excluded.started_tick,
                    ended_tick = excluded.ended_tick,
                    participants = excluded.participants,
                    dishes_served = excluded.dishes_served,
                    atmosphere_events = excluded.atmosphere_events,
                    summary = excluded.summary",
                params![
                    &record.id,
                    &record.map_id,
                    started_tick,
                    ended_tick,
                    encode_list("round", "participants", &record.participants)?,
                    encode_list("round", "dishes_served", &record.dishes_served)?,
                    encode_list("round", "atmosphere_events", &record.atmosphere_events)?,
                    &record.summary
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    fn load_round(&self, id: &str) -> Result<Option<RoundRecord>, DataError> {
        let row: Option<RoundRow> = self
            .conn
            .query_row(
                "SELECT id, map_id, started_tick, ended_tick, participants,
                        dishes_served, atmosphere_events, summary
                 FROM rounds WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(storage)?;
        row.map(decode_round).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDb {
        path: PathBuf,
    }

    impl TempDb {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mhqs-data-{name}-{}-{}.sqlite",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            Self::cleanup(&path);
            Self { path }
        }

        fn cleanup(path: &Path) {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(format!("{}-wal", path.display()));
            let _ = std::fs::remove_file(format!("{}-shm", path.display()));
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            Self::cleanup(&self.path);
        }
    }

    fn sample_profile() -> PlayerProfile {
        PlayerProfile {
            id: "p1".into(),
            display_name: "阿福".into(),
            studio: None,
            created_tick: 1,
        }
    }

    fn sample_recipe() -> RecipeRecord {
        RecipeRecord {
            id: "recipe:cabbage+chicken".into(),
            name: "白菜鸡肉清炖".into(),
            ingredients: vec!["cabbage".into(), "chicken".into()],
            tags: vec!["清甜".into(), "鲜嫩".into(), "热食".into()],
            description: "以白菜、鸡肉入馔，清炖成味；风味取向：清甜、鲜嫩、热食。".into(),
            first_cooked_tick: 120,
        }
    }

    fn sample_round() -> RoundRecord {
        RoundRecord {
            id: "round:1".into(),
            map_id: "basic_kitchen".into(),
            started_tick: 0,
            ended_tick: 900,
            participants: vec!["阿福".into()],
            dishes_served: vec!["白菜鸡肉清炖".into()],
            atmosphere_events: vec!["灯火通明".into()],
            summary: "一桌人围坐分食，堂内暖意融融。".into(),
        }
    }

    #[test]
    fn sqlite_roundtrip_persists_across_reopen() {
        let db = TempDb::new("reopen");
        {
            let mut repo = SqliteRepository::open(db.path()).unwrap();
            assert_eq!(repo.load_profile("p1").unwrap(), None);
            assert_eq!(repo.load_recipe("recipe:cabbage+chicken").unwrap(), None);
            repo.save_profile(sample_profile()).unwrap();
            repo.record_recipe(sample_recipe()).unwrap();
            repo.save_round(sample_round()).unwrap();

            // Updating a recipe refreshes descriptive fields but keeps the
            // earliest first_cooked_tick.
            let mut updated = sample_recipe();
            updated.tags.push("宴席".into());
            updated.description = "更新后的描述。".into();
            updated.first_cooked_tick = 400;
            repo.record_recipe(updated).unwrap();
            assert_eq!(repo.recipe_count().unwrap(), 1);
            assert_eq!(repo.round_count().unwrap(), 1);
            assert_eq!(repo.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        }

        // Reopen from disk: data created in the previous session is readable.
        let repo = SqliteRepository::open(db.path()).unwrap();
        assert_eq!(repo.load_profile("p1").unwrap(), Some(sample_profile()));
        let recipes = repo.list_recipes().unwrap();
        assert_eq!(recipes.len(), 1);
        assert_eq!(recipes[0].first_cooked_tick, 120);
        assert_eq!(recipes[0].name, "白菜鸡肉清炖");
        assert!(recipes[0].tags.contains(&"宴席".to_string()));
        assert_eq!(recipes[0].description, "更新后的描述。");
        assert_eq!(
            repo.load_recipe("recipe:cabbage+chicken").unwrap(),
            Some(recipes[0].clone())
        );
        assert_eq!(repo.load_round("round:1").unwrap(), Some(sample_round()));
        assert_eq!(repo.recipe_count().unwrap(), 1);
    }

    #[test]
    fn migrations_are_idempotent_and_checksummed() {
        let db = TempDb::new("migrations");
        {
            let repo = SqliteRepository::open(db.path()).unwrap();
            let applied = repo.applied_migrations().unwrap();
            assert_eq!(applied.len(), MIGRATIONS.len());
            assert_eq!(applied.last().unwrap().version, CURRENT_SCHEMA_VERSION);
            for (migration, applied) in MIGRATIONS.iter().zip(&applied) {
                assert_eq!(applied.version, migration.version);
                assert_eq!(applied.name, migration.name);
                assert_eq!(applied.checksum, migration_checksum(migration));
                assert_eq!(applied.checksum.len(), 64);
                assert!(!applied.applied_at.is_empty());
            }
        }
        // Opening again must not re-apply migrations or duplicate rows.
        let repo = SqliteRepository::open(db.path()).unwrap();
        let applied = repo.applied_migrations().unwrap();
        assert_eq!(applied.len(), MIGRATIONS.len());
        assert_eq!(repo.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn tampered_checksum_and_future_versions_are_rejected() {
        let db = TempDb::new("tamper");
        {
            SqliteRepository::open(db.path()).unwrap();
            let conn = Connection::open(db.path()).unwrap();
            conn.execute(
                "UPDATE schema_migrations SET checksum = ?1 WHERE version = 1",
                params!["0".repeat(64)],
            )
            .unwrap();
        }
        let err = SqliteRepository::open(db.path())
            .err()
            .expect("tampered checksum must be rejected");
        assert!(matches!(err, DataError::Storage(_)));
        assert!(err.to_string().contains("checksum"), "{err}");

        let future = TempDb::new("future");
        {
            SqliteRepository::open(future.path()).unwrap();
            let conn = Connection::open(future.path()).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, name, checksum, applied_at)
                 VALUES (9999, 'future', 'x', 'now')",
                [],
            )
            .unwrap();
        }
        let err = SqliteRepository::open(future.path())
            .err()
            .expect("future migration must be rejected");
        assert!(matches!(err, DataError::Storage(_)));
        assert!(err.to_string().contains("9999"), "{err}");
    }

    #[test]
    fn schema_is_descriptive_only() {
        let repo = SqliteRepository::open_in_memory().unwrap();
        let mut stmt = repo
            .conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap();
        let tables: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            tables,
            vec![
                "assets",
                "backup_metadata",
                "collection_records",
                "players",
                "recipes",
                "reports",
                "review_tasks",
                "rounds",
                "schema_migrations"
            ]
        );

        let forbidden = [
            "score",
            "scores",
            "scoring",
            "rating",
            "ratings",
            "rank",
            "ranking",
            "rankings",
            "leaderboard",
            "star",
            "stars",
            "achievement",
            "achievements",
            "contribution",
            "contributions",
            "completion",
            "bonus",
            "grade",
            "reward",
            "rewards",
            "winner",
            "winners",
            "points",
        ];
        for table in &tables {
            let mut info = repo
                .conn
                .prepare(&format!("PRAGMA table_info(\"{table}\")"))
                .unwrap();
            let columns: Vec<String> = info
                .query_map([], |row| row.get(1))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            assert!(!columns.is_empty(), "table {table} has no columns");
            for column in columns {
                let lower = column.to_ascii_lowercase();
                for word in forbidden {
                    assert!(
                        !lower.split('_').any(|part| part == word),
                        "column `{table}.{column}` looks like scoring data (`{word}`)"
                    );
                }
            }
        }

        let indexes: Vec<String> = repo
            .conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'index' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            indexes,
            vec![
                "idx_assets_status",
                "idx_backup_created",
                "idx_collection_player",
                "idx_recipes_first_cooked_tick",
                "idx_reports_target",
                "idx_rounds_started_tick"
            ]
        );
    }

    #[test]
    fn invalid_records_are_rejected() {
        let mut repo = SqliteRepository::open_in_memory().unwrap();
        let mut profile = sample_profile();
        profile.id = " ".into();
        assert!(matches!(
            repo.save_profile(profile),
            Err(DataError::Conflict(_))
        ));
        let mut recipe = sample_recipe();
        recipe.id = String::new();
        assert!(matches!(
            repo.record_recipe(recipe),
            Err(DataError::Conflict(_))
        ));
        let mut round = sample_round();
        round.started_tick = 50;
        round.ended_tick = 10;
        assert!(matches!(
            repo.save_round(round),
            Err(DataError::Conflict(_))
        ));
        let mut long_tag = sample_recipe();
        long_tag.tags = vec!["标".repeat(crate::MAX_TAG_CHARS + 1)];
        assert!(matches!(
            repo.record_recipe(long_tag),
            Err(DataError::Conflict(_))
        ));
        assert_eq!(repo.recipe_count().unwrap(), 0);
    }
}
