// SPDX-License-Identifier: Apache-2.0
//! Persistence boundary: repository traits plus an in-memory adapter for tests.
//! All records are descriptive (no scores, ratings or rankings). SQLite and
//! object-storage adapters arrive in M2/M4 behind the same trait.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DataError {
    #[error("record not found: {0}")]
    NotFound(String),
    #[error("conflicting record: {0}")]
    Conflict(String),
    #[error("storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerProfile {
    pub id: String,
    pub display_name: String,
    /// Logical studio entity id; one profile may belong to one studio.
    pub studio: Option<String>,
    pub created_tick: u64,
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

pub trait Repository {
    fn save_profile(&mut self, profile: PlayerProfile) -> Result<(), DataError>;
    fn load_profile(&self, id: &str) -> Result<Option<PlayerProfile>, DataError>;
    fn record_recipe(&mut self, record: RecipeRecord) -> Result<(), DataError>;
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
        if profile.id.trim().is_empty() {
            return Err(DataError::Conflict("profile id must not be empty".into()));
        }
        self.profiles.insert(profile.id.clone(), profile);
        Ok(())
    }

    fn load_profile(&self, id: &str) -> Result<Option<PlayerProfile>, DataError> {
        Ok(self.profiles.get(id).cloned())
    }

    fn record_recipe(&mut self, record: RecipeRecord) -> Result<(), DataError> {
        if record.id.trim().is_empty() {
            return Err(DataError::Conflict("recipe id must not be empty".into()));
        }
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

    fn list_recipes(&self) -> Result<Vec<RecipeRecord>, DataError> {
        Ok(self.recipes.values().cloned().collect())
    }

    fn save_round(&mut self, record: RoundRecord) -> Result<(), DataError> {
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
}
