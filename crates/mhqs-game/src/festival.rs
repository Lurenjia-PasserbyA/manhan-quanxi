// SPDX-License-Identifier: Apache-2.0
//! Config-driven festivals (M4). The server clock decides which festival is
//! active; festivals only change visuals (theme color, asset pack, decorations,
//! UI theme, BGM, map overlay). There are no numeric bonuses, no gacha and no
//! scores — `deny_unknown_fields` plus the schema below reject any such field.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const FESTIVAL_SCHEMA: &str = "mhqs.festivals.v1";
/// Official catalog compiled into the crate (also usable from wasm).
pub const OFFICIAL_FESTIVALS_JSON: &str = include_str!("../../../configs/festivals.json");
pub const MAX_UPCOMING_FESTIVALS: usize = 3;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FestivalError {
    #[error("failed to parse festival config: {0}")]
    Parse(String),
    #[error("unsupported festival schema `{0}`, expected `{FESTIVAL_SCHEMA}`")]
    UnsupportedSchema(String),
    #[error("festival `{id}` is invalid: {reason}")]
    Invalid { id: String, reason: String },
    #[error("duplicate festival id `{0}`")]
    DuplicateId(String),
}

/// One festival window. Purely visual metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FestivalDef {
    pub festival_id: String,
    pub name: String,
    pub starts_at_ms: u64,
    pub ends_at_ms: u64,
    /// CSS hex color such as `#2f6f8f`.
    pub theme_color: String,
    pub asset_pack: String,
    #[serde(default)]
    pub decorations: Vec<String>,
    pub ui_theme: String,
    pub bgm_ref: String,
    pub map_overlay: String,
}

impl FestivalDef {
    pub fn is_active_at(&self, now_ms: u64) -> bool {
        now_ms >= self.starts_at_ms && now_ms < self.ends_at_ms
    }

    fn validate(&self) -> Result<(), FestivalError> {
        let invalid = |reason: &str| FestivalError::Invalid {
            id: self.festival_id.clone(),
            reason: reason.to_string(),
        };
        if self.festival_id.trim().is_empty() {
            return Err(invalid("festival_id must not be empty"));
        }
        if self.name.trim().is_empty() {
            return Err(invalid("name must not be empty"));
        }
        if self.ends_at_ms <= self.starts_at_ms {
            return Err(invalid("ends_at_ms must be greater than starts_at_ms"));
        }
        if !self.theme_color.starts_with('#') || self.theme_color.len() != 7 {
            return Err(invalid("theme_color must be a #rrggbb hex color"));
        }
        if self.asset_pack.trim().is_empty()
            || self.ui_theme.trim().is_empty()
            || self.bgm_ref.trim().is_empty()
            || self.map_overlay.trim().is_empty()
        {
            return Err(invalid(
                "asset_pack, ui_theme, bgm_ref and map_overlay must not be empty",
            ));
        }
        if self.decorations.iter().any(|item| item.trim().is_empty()) {
            return Err(invalid("decoration names must not be empty"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FestivalCatalog {
    pub schema: String,
    pub festivals: Vec<FestivalDef>,
}

impl FestivalCatalog {
    pub fn from_json(json: &str) -> Result<Self, FestivalError> {
        let catalog: Self =
            serde_json::from_str(json).map_err(|err| FestivalError::Parse(err.to_string()))?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Official festival catalog shipped with the repository.
    pub fn official() -> Self {
        Self::from_json(OFFICIAL_FESTIVALS_JSON)
            .expect("configs/festivals.json must be valid (checked by tests and lint)")
    }

    pub fn validate(&self) -> Result<(), FestivalError> {
        if self.schema != FESTIVAL_SCHEMA {
            return Err(FestivalError::UnsupportedSchema(self.schema.clone()));
        }
        if self.festivals.is_empty() {
            return Err(FestivalError::Invalid {
                id: "<catalog>".into(),
                reason: "at least one festival is required".into(),
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        for festival in &self.festivals {
            if !seen.insert(festival.festival_id.clone()) {
                return Err(FestivalError::DuplicateId(festival.festival_id.clone()));
            }
            festival.validate()?;
        }
        Ok(())
    }

    /// Latest-started festival active at `now_ms` (deterministic tie-break by id).
    pub fn active_at(&self, now_ms: u64) -> Option<&FestivalDef> {
        self.festivals
            .iter()
            .filter(|festival| festival.is_active_at(now_ms))
            .max_by(|a, b| {
                a.starts_at_ms
                    .cmp(&b.starts_at_ms)
                    .then_with(|| b.festival_id.cmp(&a.festival_id))
            })
    }

    /// Next festivals starting after `now_ms`, sorted by start time.
    pub fn upcoming_at(&self, now_ms: u64, limit: usize) -> Vec<&FestivalDef> {
        let mut upcoming: Vec<&FestivalDef> = self
            .festivals
            .iter()
            .filter(|festival| festival.starts_at_ms > now_ms)
            .collect();
        upcoming.sort_by(|a, b| {
            a.starts_at_ms
                .cmp(&b.starts_at_ms)
                .then_with(|| a.festival_id.cmp(&b.festival_id))
        });
        upcoming.truncate(limit);
        upcoming
    }

    pub fn by_id(&self, festival_id: &str) -> Option<&FestivalDef> {
        self.festivals
            .iter()
            .find(|festival| festival.festival_id == festival_id)
    }
}

impl Default for FestivalCatalog {
    fn default() -> Self {
        Self::official()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_catalog_is_valid_and_has_active_winter_festival() {
        let catalog = FestivalCatalog::official();
        catalog.validate().unwrap();
        assert!(catalog.festivals.len() >= 5);
        // 2026-12-25T00:00:00+08:00 is inside 冬至 (2026-12-20..2026-12-28).
        let now = 1_798_099_200_000;
        let active = catalog.active_at(now).expect("winter festival active");
        assert_eq!(active.festival_id, "winter_solstice");
        assert_eq!(active.theme_color, "#2f6f8f");
        assert!(active.decorations.contains(&"dumpling_steam".to_string()));
        let upcoming = catalog.upcoming_at(now, MAX_UPCOMING_FESTIVALS);
        assert_eq!(upcoming.len(), 3);
        assert_eq!(upcoming[0].festival_id, "laba");
        assert_eq!(upcoming[1].festival_id, "spring_festival");
        assert_eq!(upcoming[2].festival_id, "lantern_festival");
        assert!(catalog.active_at(active.ends_at_ms).is_none());
        assert!(catalog.active_at(active.starts_at_ms).is_some());
    }

    #[test]
    fn config_rejects_bonus_fields_bad_windows_and_duplicates() {
        let json = r##"{
            "schema": "mhqs.festivals.v1",
            "festivals": [{
                "festival_id": "x", "name": "X",
                "starts_at_ms": 10, "ends_at_ms": 20,
                "theme_color": "#112233", "asset_pack": "p",
                "ui_theme": "u", "bgm_ref": "b", "map_overlay": "o",
                "score_bonus": 5
            }]
        }"##;
        assert!(matches!(
            FestivalCatalog::from_json(json),
            Err(FestivalError::Parse(_))
        ));

        let base = FestivalCatalog::official();
        let mut bad_window = base.clone();
        bad_window.festivals[0].ends_at_ms = bad_window.festivals[0].starts_at_ms;
        assert!(matches!(
            bad_window.validate(),
            Err(FestivalError::Invalid { .. })
        ));

        let mut dup = base.clone();
        let copy = dup.festivals[0].clone();
        dup.festivals.push(copy);
        assert!(matches!(dup.validate(), Err(FestivalError::DuplicateId(_))));

        let mut bad_color = base;
        bad_color.festivals[0].theme_color = "red".into();
        assert!(matches!(
            bad_color.validate(),
            Err(FestivalError::Invalid { .. })
        ));
    }

    #[test]
    fn catalog_without_bonus_vocabulary() {
        let text = OFFICIAL_FESTIVALS_JSON.to_lowercase();
        for banned in ["bonus", "score", "rating", "gacha", "reward", "price"] {
            assert!(
                !text.contains(banned),
                "festival config must not use {banned}"
            );
        }
    }
}
