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

use crate::{DataError, PlayerProfile, RecipeRecord, Repository, RoundRecord};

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
];

/// Highest migration version supported by this build.
pub const CURRENT_SCHEMA_VERSION: i64 = 2;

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
            vec!["players", "recipes", "rounds", "schema_migrations"]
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
            vec!["idx_recipes_first_cooked_tick", "idx_rounds_started_tick"]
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
