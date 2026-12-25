// SPDX-License-Identifier: Apache-2.0
//! Persistence boundary: repository traits plus in-memory and SQLite adapters.
//! All records are descriptive (no scores, ratings or rankings).
//!
//! * [`MemoryRepository`] — deterministic in-memory adapter for tests.
//! * [`SqliteRepository`] — file-backed MVP adapter with versioned migrations.

pub mod backup;
pub mod sqlite;
pub mod ugc;

use std::collections::BTreeMap;

use mhqs_game::Recipe;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use backup::{
    create_backup, restore_backup, restore_drill, verify_backup, BackupRecord, BackupVerification,
    RestoreDrillReport, BACKUP_SCOPES, MIN_BACKUP_SCHEMA_VERSION,
};
pub use sqlite::{Migration, SqliteRepository, CURRENT_SCHEMA_VERSION, MIGRATIONS};
pub use ugc::{
    scan_risk_flags, sniff_mime, AssetRecord, AssetStatus, ReportRecord, ReviewTaskRecord,
    SubmitOutcome, UgcError, UgcService, UGC_ALLOWED_MIMES, UGC_MAX_BYTES, UGC_REPORT_REASONS,
    UGC_REPORT_TARGETS, UGC_ZONES,
};

/// Maximum character lengths for stored descriptive fields.
pub const MAX_ID_CHARS: usize = 64;
pub const MAX_NAME_CHARS: usize = 64;
pub const MAX_TAG_CHARS: usize = 16;
pub const MAX_TEXT_CHARS: usize = 512;
pub const MAX_LIST_ITEMS: usize = 64;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DataError {
    #[error("record not found: {0}")]
    NotFound(String),
    #[error("conflicting record: {0}")]
    Conflict(String),
    #[error("storage error: {0}")]
    Storage(String),
}

fn check_text(kind: &str, field: &str, value: &str, max: usize) -> Result<(), DataError> {
    if value.chars().count() > max {
        return Err(DataError::Conflict(format!(
            "{kind} field `{field}` exceeds {max} characters"
        )));
    }
    Ok(())
}

fn check_id(kind: &str, id: &str) -> Result<(), DataError> {
    if id.trim().is_empty() {
        return Err(DataError::Conflict(format!("{kind} id must not be empty")));
    }
    check_text(kind, "id", id, MAX_ID_CHARS)
}

fn check_list(kind: &str, field: &str, values: &[String]) -> Result<(), DataError> {
    if values.len() > MAX_LIST_ITEMS {
        return Err(DataError::Conflict(format!(
            "{kind} field `{field}` exceeds {MAX_LIST_ITEMS} items"
        )));
    }
    for value in values {
        check_text(
            kind,
            field,
            value,
            if field == "tags" {
                MAX_TAG_CHARS
            } else {
                MAX_NAME_CHARS
            },
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub id: String,
    pub display_name: String,
    /// Logical studio entity id; one profile may belong to one studio.
    pub studio: Option<String>,
    pub created_tick: u64,
}

impl PlayerProfile {
    pub fn validate(&self) -> Result<(), DataError> {
        check_id("profile", &self.id)?;
        if self.display_name.trim().is_empty() {
            return Err(DataError::Conflict(
                "profile display_name must not be empty".into(),
            ));
        }
        check_text(
            "profile",
            "display_name",
            &self.display_name,
            MAX_NAME_CHARS,
        )?;
        if let Some(studio) = &self.studio {
            check_text("profile", "studio", studio, MAX_ID_CHARS)?;
        }
        Ok(())
    }
}

/// A dish the kitchen has cooked; `recipe` keeps the descriptive recipe text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeRecord {
    pub id: String,
    pub name: String,
    pub ingredients: Vec<String>,
    pub tags: Vec<String>,
    pub description: String,
    pub first_cooked_tick: u64,
}

impl RecipeRecord {
    /// Build a persistence record from a generated recipe.
    pub fn from_recipe(recipe: &Recipe, first_cooked_tick: u64) -> Self {
        Self {
            id: recipe.id.clone(),
            name: recipe.name.clone(),
            ingredients: recipe
                .ingredients
                .iter()
                .map(|kind| kind.as_str().to_string())
                .collect(),
            tags: recipe.tags.clone(),
            description: recipe.description.clone(),
            first_cooked_tick,
        }
    }

    pub fn validate(&self) -> Result<(), DataError> {
        check_id("recipe", &self.id)?;
        if self.name.trim().is_empty() {
            return Err(DataError::Conflict("recipe name must not be empty".into()));
        }
        check_text("recipe", "name", &self.name, MAX_NAME_CHARS)?;
        check_list("recipe", "ingredients", &self.ingredients)?;
        check_list("recipe", "tags", &self.tags)?;
        check_text("recipe", "description", &self.description, MAX_TEXT_CHARS)
    }
}

/// Outcome of one collaborative round, kept as an event log + descriptive
/// summary (explicitly no score / winner / ranking fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundRecord {
    pub id: String,
    pub map_id: String,
    pub started_tick: u64,
    pub ended_tick: u64,
    pub participants: Vec<String>,
    pub dishes_served: Vec<String>,
    pub atmosphere_events: Vec<String>,
    pub summary: String,
}

impl RoundRecord {
    pub fn validate(&self) -> Result<(), DataError> {
        check_id("round", &self.id)?;
        if self.map_id.trim().is_empty() {
            return Err(DataError::Conflict("round map_id must not be empty".into()));
        }
        check_text("round", "map_id", &self.map_id, MAX_ID_CHARS)?;
        if self.ended_tick < self.started_tick {
            return Err(DataError::Conflict(
                "round ended_tick must not precede started_tick".into(),
            ));
        }
        check_list("round", "participants", &self.participants)?;
        check_list("round", "dishes_served", &self.dishes_served)?;
        check_list("round", "atmosphere_events", &self.atmosphere_events)?;
        check_text("round", "summary", &self.summary, MAX_TEXT_CHARS)
    }
}

pub trait Repository {
    fn save_profile(&mut self, profile: PlayerProfile) -> Result<(), DataError>;
    fn load_profile(&self, id: &str) -> Result<Option<PlayerProfile>, DataError>;
    fn record_recipe(&mut self, record: RecipeRecord) -> Result<(), DataError>;
    fn load_recipe(&self, id: &str) -> Result<Option<RecipeRecord>, DataError>;
    fn list_recipes(&self) -> Result<Vec<RecipeRecord>, DataError>;
    fn save_round(&mut self, record: RoundRecord) -> Result<(), DataError>;
    fn load_round(&self, id: &str) -> Result<Option<RoundRecord>, DataError>;
}

/// Deterministic in-memory repository (BTreeMap backed).
#[derive(Debug, Default)]
pub struct MemoryRepository {
    profiles: BTreeMap<String, PlayerProfile>,
    recipes: BTreeMap<String, RecipeRecord>,
    rounds: BTreeMap<String, RoundRecord>,
}

impl MemoryRepository {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn recipe_count(&self) -> usize {
        self.recipes.len()
    }

    pub fn round_count(&self) -> usize {
        self.rounds.len()
    }
}

impl Repository for MemoryRepository {
    fn save_profile(&mut self, profile: PlayerProfile) -> Result<(), DataError> {
        profile.validate()?;
        self.profiles.insert(profile.id.clone(), profile);
        Ok(())
    }

    fn load_profile(&self, id: &str) -> Result<Option<PlayerProfile>, DataError> {
        Ok(self.profiles.get(id).cloned())
    }

    fn record_recipe(&mut self, record: RecipeRecord) -> Result<(), DataError> {
        record.validate()?;
        // Keep the first time a recipe was cooked; refresh descriptive fields.
        self.recipes
            .entry(record.id.clone())
            .and_modify(|existing| {
                existing.name = record.name.clone();
                existing.ingredients = record.ingredients.clone();
                existing.tags = record.tags.clone();
                existing.description = record.description.clone();
                existing.first_cooked_tick =
                    existing.first_cooked_tick.min(record.first_cooked_tick);
            })
            .or_insert(record);
        Ok(())
    }

    fn load_recipe(&self, id: &str) -> Result<Option<RecipeRecord>, DataError> {
        Ok(self.recipes.get(id).cloned())
    }

    fn list_recipes(&self) -> Result<Vec<RecipeRecord>, DataError> {
        Ok(self.recipes.values().cloned().collect())
    }

    fn save_round(&mut self, record: RoundRecord) -> Result<(), DataError> {
        record.validate()?;
        self.rounds.insert(record.id.clone(), record);
        Ok(())
    }

    fn load_round(&self, id: &str) -> Result<Option<RoundRecord>, DataError> {
        Ok(self.rounds.get(id).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mhqs_game::{generate_recipe, IngredientKind};

    fn sample_recipe() -> RecipeRecord {
        RecipeRecord {
            id: "recipe:cabbage-chicken".into(),
            name: "白菜鸡".into(),
            ingredients: vec!["cabbage".into(), "chicken".into()],
            tags: vec!["清香".into(), "暖胃".into()],
            description: "清甜与鲜香相融的家常味道。".into(),
            first_cooked_tick: 120,
        }
    }

    #[test]
    fn memory_repository_roundtrip() {
        let mut repo = MemoryRepository::new();
        assert_eq!(repo.load_profile("p1").unwrap(), None);
        repo.save_profile(PlayerProfile {
            id: "p1".into(),
            display_name: "阿福".into(),
            studio: None,
            created_tick: 1,
        })
        .unwrap();
        assert_eq!(
            repo.load_profile("p1").unwrap().unwrap().display_name,
            "阿福"
        );
        assert!(repo.record_recipe(sample_recipe()).is_ok());
        assert_eq!(repo.recipe_count(), 1);
        assert_eq!(
            repo.load_recipe("recipe:cabbage-chicken").unwrap(),
            Some(sample_recipe())
        );
        // Updating a recipe keeps the earliest first_cooked_tick.
        let mut updated = sample_recipe();
        updated.tags.push("新标签".into());
        updated.first_cooked_tick = 300;
        repo.record_recipe(updated).unwrap();
        let recipes = repo.list_recipes().unwrap();
        assert_eq!(recipes.len(), 1);
        assert_eq!(recipes[0].first_cooked_tick, 120);
        assert_eq!(recipes[0].tags.len(), 3);

        let round = RoundRecord {
            id: "round:1".into(),
            map_id: "basic_kitchen".into(),
            started_tick: 0,
            ended_tick: 900,
            participants: vec!["阿福".into()],
            dishes_served: vec!["白菜鸡".into()],
            atmosphere_events: vec!["灯火通明".into()],
            summary: "一桌人围坐分食，堂内暖意融融。".into(),
        };
        repo.save_round(round.clone()).unwrap();
        assert_eq!(repo.load_round("round:1").unwrap(), Some(round));
        assert!(repo
            .save_profile(PlayerProfile {
                id: " ".into(),
                display_name: String::new(),
                studio: None,
                created_tick: 0,
            })
            .is_err());
        assert_eq!(repo.round_count(), 1);
    }

    #[test]
    fn validation_rejects_empty_and_overlong_records() {
        let mut repo = MemoryRepository::new();
        let mut bad_recipe = sample_recipe();
        bad_recipe.id = " ".into();
        assert!(matches!(
            repo.record_recipe(bad_recipe),
            Err(DataError::Conflict(_))
        ));
        let mut long_name = sample_recipe();
        long_name.name = "菜".repeat(MAX_NAME_CHARS + 1);
        assert!(matches!(
            repo.record_recipe(long_name),
            Err(DataError::Conflict(_))
        ));
        let mut long_tag = sample_recipe();
        long_tag.tags.push("标".repeat(MAX_TAG_CHARS + 1));
        assert!(matches!(
            repo.record_recipe(long_tag),
            Err(DataError::Conflict(_))
        ));
        let mut bad_round = RoundRecord {
            id: "round:bad".into(),
            map_id: "basic_kitchen".into(),
            started_tick: 50,
            ended_tick: 10,
            participants: Vec::new(),
            dishes_served: Vec::new(),
            atmosphere_events: Vec::new(),
            summary: String::new(),
        };
        assert!(matches!(
            repo.save_round(bad_round.clone()),
            Err(DataError::Conflict(_))
        ));
        bad_round.ended_tick = 60;
        assert!(repo.save_round(bad_round).is_ok());
        let profile = PlayerProfile {
            id: "p".into(),
            display_name: "名".repeat(MAX_NAME_CHARS + 1),
            studio: None,
            created_tick: 0,
        };
        assert!(matches!(
            repo.save_profile(profile),
            Err(DataError::Conflict(_))
        ));
    }

    #[test]
    fn recipe_record_converts_generated_recipe() {
        let recipe = generate_recipe(&[IngredientKind::Cabbage, IngredientKind::Chicken]).unwrap();
        let record = RecipeRecord::from_recipe(&recipe, 321);
        assert_eq!(record.id, recipe.id);
        assert_eq!(record.name, recipe.name);
        assert_eq!(record.ingredients, vec!["cabbage", "chicken"]);
        assert_eq!(record.tags, recipe.tags);
        assert_eq!(record.description, recipe.description);
        assert_eq!(record.first_cooked_tick, 321);
        record.validate().unwrap();
    }
}
