// SPDX-License-Identifier: Apache-2.0
//! Collection book (M4): recipes, skins, maps and festivals unlocked by
//! participation. Purely descriptive — there is no completion percentage, no
//! score, no achievement value and no ranking, only "unlocked / not unlocked".

use std::collections::BTreeMap;

use mhqs_scene::MapDefinition;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::festival::FestivalDef;
use crate::recipe::Recipe;
use crate::room::skin_def;

pub const COLLECTION_TYPES: [&str; 4] = ["recipe", "skin", "map", "festival"];
pub const MAX_COLLECTION_ID_CHARS: usize = 64;
pub const MAX_COLLECTION_LABEL_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CollectionError {
    #[error("unknown collection type `{0}` (allowed: recipe, skin, map, festival)")]
    UnknownType(String),
    #[error("collection {field} must be non-empty and at most {max} characters")]
    InvalidField { field: &'static str, max: usize },
}

/// One unlocked entry. Only records that the entry is unlocked; there is no
/// progress counter or point value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionEntry {
    pub collection_type: String,
    pub target_id: String,
    pub label: String,
    pub source_ref: String,
    pub unlocked_at_ms: u64,
}

impl CollectionEntry {
    pub fn validate(&self) -> Result<(), CollectionError> {
        if !COLLECTION_TYPES.contains(&self.collection_type.as_str()) {
            return Err(CollectionError::UnknownType(self.collection_type.clone()));
        }
        for (field, value) in [
            ("target_id", self.target_id.as_str()),
            ("label", self.label.as_str()),
            ("source_ref", self.source_ref.as_str()),
        ] {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_COLLECTION_LABEL_CHARS {
                return Err(CollectionError::InvalidField {
                    field,
                    max: MAX_COLLECTION_LABEL_CHARS,
                });
            }
        }
        Ok(())
    }
}

/// Unlocked collection entries keyed by `(collection_type, target_id)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionBook {
    entries: BTreeMap<(String, String), CollectionEntry>,
}

impl CollectionBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Unlock one entry; returns `true` when it was newly unlocked. Unlocking an
    /// already-unlocked entry is a no-op that keeps the earliest timestamp.
    pub fn unlock(&mut self, entry: CollectionEntry) -> Result<bool, CollectionError> {
        entry.validate()?;
        let key = (entry.collection_type.clone(), entry.target_id.clone());
        if self.entries.contains_key(&key) {
            return Ok(false);
        }
        self.entries.insert(key, entry);
        Ok(true)
    }

    pub fn is_unlocked(&self, collection_type: &str, target_id: &str) -> bool {
        self.entries
            .contains_key(&(collection_type.to_string(), target_id.to_string()))
    }

    pub fn entries(&self) -> Vec<CollectionEntry> {
        self.entries.values().cloned().collect()
    }

    pub fn by_type(&self, collection_type: &str) -> Vec<CollectionEntry> {
        self.entries
            .values()
            .filter(|entry| entry.collection_type == collection_type)
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Participation unlock: a dish that has been plated/served.
    pub fn unlock_recipe(&mut self, recipe: &Recipe, now_ms: u64) -> Result<bool, CollectionError> {
        self.unlock(CollectionEntry {
            collection_type: "recipe".into(),
            target_id: recipe.id.clone(),
            label: recipe.name.clone(),
            source_ref: format!("cook:{}", recipe.id),
            unlocked_at_ms: now_ms,
        })
    }

    /// Participation unlock: taking part in a banquet/atmosphere event.
    pub fn unlock_skin(
        &mut self,
        skin_id: &str,
        source_ref: &str,
        now_ms: u64,
    ) -> Result<bool, CollectionError> {
        let label = skin_def(skin_id)
            .map(|skin| skin.label.to_string())
            .unwrap_or_else(|| skin_id.to_string());
        self.unlock(CollectionEntry {
            collection_type: "skin".into(),
            target_id: skin_id.to_string(),
            label,
            source_ref: source_ref.to_string(),
            unlocked_at_ms: now_ms,
        })
    }

    /// Participation unlock: visiting a map.
    pub fn unlock_map(
        &mut self,
        map: &MapDefinition,
        now_ms: u64,
    ) -> Result<bool, CollectionError> {
        self.unlock(CollectionEntry {
            collection_type: "map".into(),
            target_id: map.map_id.clone(),
            label: map.name.clone(),
            source_ref: format!("join:{}", map.map_id),
            unlocked_at_ms: now_ms,
        })
    }

    /// Participation unlock: being in a room while the festival is active.
    pub fn unlock_festival(
        &mut self,
        festival: &FestivalDef,
        now_ms: u64,
    ) -> Result<bool, CollectionError> {
        self.unlock(CollectionEntry {
            collection_type: "festival".into(),
            target_id: festival.festival_id.clone(),
            label: festival.name.clone(),
            source_ref: format!("festival:{}", festival.festival_id),
            unlocked_at_ms: now_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::festival::FestivalCatalog;
    use crate::recipe::generate_recipe;
    use crate::IngredientKind;
    use std::path::PathBuf;

    #[test]
    fn participation_unlocks_are_idempotent_and_descriptive() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let map = MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap();
        let mut book = CollectionBook::new();
        assert!(book.is_empty());
        assert!(book.unlock_map(&map, 100).unwrap());
        assert!(!book.unlock_map(&map, 999).unwrap());
        assert_eq!(book.by_type("map")[0].unlocked_at_ms, 100);

        let recipe = generate_recipe(&[IngredientKind::Cabbage, IngredientKind::Chicken]).unwrap();
        assert!(book.unlock_recipe(&recipe, 120).unwrap());
        assert!(book.is_unlocked("recipe", &recipe.id));
        assert!(!book.unlock_recipe(&recipe, 130).unwrap());

        assert!(book.unlock_skin("chef_jade", "banquet:open", 140).unwrap());
        let catalog = FestivalCatalog::official();
        let festival = catalog.by_id("winter_solstice").unwrap();
        assert!(book.unlock_festival(festival, 150).unwrap());
        assert_eq!(book.by_type("festival").len(), 1);
        assert_eq!(book.len(), 4);

        // Only unlocked entries exist; nothing like a completion ratio is exposed.
        assert!(!book.is_unlocked("skin", "chef_gold"));
        let entries = book.entries();
        let json = serde_json::to_string(&entries).unwrap().to_lowercase();
        for banned in ["percent", "progress", "score", "rank", "achievement"] {
            assert!(
                !json.contains(banned),
                "collection must stay descriptive: {banned}"
            );
        }
    }

    #[test]
    fn invalid_entries_are_rejected() {
        let mut book = CollectionBook::new();
        let err = book
            .unlock(CollectionEntry {
                collection_type: "achievement".into(),
                target_id: "x".into(),
                label: "x".into(),
                source_ref: "x".into(),
                unlocked_at_ms: 0,
            })
            .unwrap_err();
        assert!(matches!(err, CollectionError::UnknownType(_)));
        let err = book
            .unlock(CollectionEntry {
                collection_type: "map".into(),
                target_id: " ".into(),
                label: "x".into(),
                source_ref: "x".into(),
                unlocked_at_ms: 0,
            })
            .unwrap_err();
        assert!(matches!(err, CollectionError::InvalidField { .. }));
        assert!(book.is_empty());
    }
}
