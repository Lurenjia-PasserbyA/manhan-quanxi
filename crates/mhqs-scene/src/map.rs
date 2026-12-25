// SPDX-License-Identifier: Apache-2.0
//! Data-driven map definition (`mhqs.map.v1`) with strict validation.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;

use glam::Vec3;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAP_SCHEMA: &str = "mhqs.map.v1";
pub const ALLOWED_VIEWS: [&str; 3] = ["first_person", "third_person", "top_down"];
pub const WORKSTATION_KINDS: [&str; 4] = ["pantry", "prep_table", "stove", "serving_counter"];
pub const REGION_KINDS: [&str; 7] = [
    "kitchen",
    "dining",
    "pass",
    "courtyard",
    "private_room",
    "viewing",
    "market",
];
pub const PROP_KINDS: [&str; 4] = ["lantern", "shelf", "plant", "banner"];
/// Ambient passer-by kinds (presentation only).
pub const AMBIENT_NPC_KINDS: [&str; 5] = ["stroller", "guest", "child", "vendor", "elder"];

#[derive(Debug, Error)]
pub enum MapError {
    #[error("failed to read map file `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse map JSON: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("unsupported map schema `{0}`, expected `{MAP_SCHEMA}`")]
    UnsupportedSchema(String),
    #[error("map field `{field}` is invalid: {reason}")]
    InvalidField { field: String, reason: String },
    #[error("duplicate {kind} id `{id}`")]
    DuplicateId { kind: &'static str, id: String },
    #[error("unknown {kind} kind `{value}` (allowed: {allowed})")]
    UnknownKind {
        kind: &'static str,
        value: String,
        allowed: String,
    },
    #[error("view `{0}` is not supported (allowed: first_person, third_person, top_down)")]
    UnknownView(String),
    #[error("default_view `{view}` must be listed in allowed_views")]
    DefaultViewNotAllowed { view: String },
}

fn check_finite(field: &str, values: &[f32]) -> Result<(), MapError> {
    if values.iter().any(|v| !v.is_finite()) {
        return Err(MapError::InvalidField {
            field: field.to_string(),
            reason: "contains a non-finite number".into(),
        });
    }
    Ok(())
}

fn check_non_negative(field: &str, value: f32) -> Result<(), MapError> {
    if !value.is_finite() || value < 0.0 {
        return Err(MapError::InvalidField {
            field: field.to_string(),
            reason: format!("must be a finite non-negative number, got {value}"),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RoomDef {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl RoomDef {
    pub fn min_vec(&self) -> Vec3 {
        Vec3::from_array(self.min)
    }

    pub fn max_vec(&self) -> Vec3 {
        Vec3::from_array(self.max)
    }

    pub fn contains_xz(&self, point: Vec3) -> bool {
        point.x >= self.min[0]
            && point.x <= self.max[0]
            && point.z >= self.min[2]
            && point.z <= self.max[2]
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RegionDef {
    pub id: String,
    pub kind: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl RegionDef {
    pub fn min_vec(&self) -> Vec3 {
        Vec3::from_array(self.min)
    }
    pub fn max_vec(&self) -> Vec3 {
        Vec3::from_array(self.max)
    }
    pub fn contains_xz(&self, p: Vec3) -> bool {
        p.x >= self.min[0] && p.x <= self.max[0] && p.z >= self.min[2] && p.z <= self.max[2]
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SpawnPointDef {
    pub id: String,
    pub position: [f32; 3],
    pub yaw_deg: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkstationDef {
    pub id: String,
    pub kind: String,
    pub position: [f32; 3],
    pub yaw_deg: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct InteractionPointDef {
    pub id: String,
    pub kind: String,
    pub position: [f32; 3],
    pub radius: f32,
    #[serde(default)]
    pub target_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SeatDef {
    pub id: String,
    pub position: [f32; 3],
    pub yaw_deg: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BanquetTableDef {
    pub id: String,
    pub position: [f32; 3],
    pub radius: f32,
    pub seats: Vec<SeatDef>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PropDef {
    pub kind: String,
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw_deg: f32,
    #[serde(default = "default_scale")]
    pub scale: f32,
}

fn default_scale() -> f32 {
    1.0
}

fn default_roam_radius() -> f32 {
    2.0
}

/// Spawn definition for an ambient passer-by (pure atmosphere, no gameplay
/// effect, never participates in scoring or adjudication).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AmbientSpawnDef {
    pub id: String,
    pub kind: String,
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw_deg: f32,
    #[serde(default = "default_roam_radius")]
    pub roam_radius: f32,
}

/// Complete map definition loaded from `maps/*.json`.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MapDefinition {
    pub schema: String,
    pub map_id: String,
    pub name: String,
    pub theme_id: String,
    pub room: RoomDef,
    #[serde(default)]
    pub regions: Vec<RegionDef>,
    #[serde(default)]
    pub spawn_points: Vec<SpawnPointDef>,
    #[serde(default)]
    pub workstations: Vec<WorkstationDef>,
    #[serde(default)]
    pub interaction_points: Vec<InteractionPointDef>,
    #[serde(default)]
    pub banquet_tables: Vec<BanquetTableDef>,
    #[serde(default)]
    pub props: Vec<PropDef>,
    /// Ambient passers-by (M4, presentation only).
    #[serde(default)]
    pub ambient_spawns: Vec<AmbientSpawnDef>,
    /// Theme ids selectable in this map (empty means only `theme_id`).
    #[serde(default)]
    pub allowed_themes: Vec<String>,
    pub allowed_views: Vec<String>,
    pub default_view: String,
}

impl MapDefinition {
    /// Load and validate a map from disk.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, MapError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| MapError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_json(&text)
    }

    /// Parse and validate a map from JSON text.
    pub fn from_json(json: &str) -> Result<Self, MapError> {
        let map: Self = serde_json::from_str(json)?;
        map.validate()?;
        Ok(map)
    }

    /// Validate every field, returning a descriptive error on the first problem.
    pub fn validate(&self) -> Result<(), MapError> {
        if self.schema != MAP_SCHEMA {
            return Err(MapError::UnsupportedSchema(self.schema.clone()));
        }
        if self.map_id.trim().is_empty() {
            return Err(MapError::InvalidField {
                field: "map_id".into(),
                reason: "must not be empty".into(),
            });
        }
        if self.name.trim().is_empty() {
            return Err(MapError::InvalidField {
                field: "name".into(),
                reason: "must not be empty".into(),
            });
        }
        if self.theme_id.trim().is_empty() {
            return Err(MapError::InvalidField {
                field: "theme_id".into(),
                reason: "must not be empty".into(),
            });
        }
        check_finite("room.min", &self.room.min)?;
        check_finite("room.max", &self.room.max)?;
        for axis in 0..3 {
            if self.room.max[axis] <= self.room.min[axis] {
                return Err(MapError::InvalidField {
                    field: "room".into(),
                    reason: format!(
                        "max must be greater than min on axis {axis} (min={:?}, max={:?})",
                        self.room.min, self.room.max
                    ),
                });
            }
        }
        if self.room.max[1] - self.room.min[1] < 2.0 {
            return Err(MapError::InvalidField {
                field: "room".into(),
                reason: "room height must be at least 2.0m".into(),
            });
        }

        let mut region_ids = HashSet::new();
        for (i, region) in self.regions.iter().enumerate() {
            if !region_ids.insert(region.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "region",
                    id: region.id.clone(),
                });
            }
            if !REGION_KINDS.contains(&region.kind.as_str()) {
                return Err(MapError::UnknownKind {
                    kind: "region",
                    value: region.kind.clone(),
                    allowed: REGION_KINDS.join(", "),
                });
            }
            let field = format!("regions[{i}].{}", region.id);
            check_finite(&field, &region.min)?;
            check_finite(&field, &region.max)?;
            for axis in 0..3 {
                if region.max[axis] <= region.min[axis] {
                    return Err(MapError::InvalidField {
                        field,
                        reason: format!("max must be greater than min on axis {axis}"),
                    });
                }
            }
        }

        if self.spawn_points.is_empty() {
            return Err(MapError::InvalidField {
                field: "spawn_points".into(),
                reason: "at least one spawn point is required".into(),
            });
        }
        let mut spawn_ids = HashSet::new();
        for spawn in &self.spawn_points {
            if !spawn_ids.insert(spawn.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "spawn_point",
                    id: spawn.id.clone(),
                });
            }
            let field = format!("spawn_points.{}", spawn.id);
            check_finite(&field, &spawn.position)?;
            check_finite(&field, &[spawn.yaw_deg])?;
            if !self.room.contains_xz(Vec3::from_array(spawn.position)) {
                return Err(MapError::InvalidField {
                    field,
                    reason: format!("position {:?} lies outside the room", spawn.position),
                });
            }
        }

        let mut station_ids = HashSet::new();
        for station in &self.workstations {
            if !station_ids.insert(station.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "workstation",
                    id: station.id.clone(),
                });
            }
            if !WORKSTATION_KINDS.contains(&station.kind.as_str()) {
                return Err(MapError::UnknownKind {
                    kind: "workstation",
                    value: station.kind.clone(),
                    allowed: WORKSTATION_KINDS.join(", "),
                });
            }
            let field = format!("workstations.{}", station.id);
            check_finite(&field, &station.position)?;
            check_finite(&field, &[station.yaw_deg])?;
            if !self.room.contains_xz(Vec3::from_array(station.position)) {
                return Err(MapError::InvalidField {
                    field,
                    reason: format!("position {:?} lies outside the room", station.position),
                });
            }
        }

        let mut point_ids = HashSet::new();
        for point in &self.interaction_points {
            if !point_ids.insert(point.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "interaction_point",
                    id: point.id.clone(),
                });
            }
            let field = format!("interaction_points.{}", point.id);
            check_finite(&field, &point.position)?;
            check_non_negative(&format!("{field}.radius"), point.radius)?;
            if point.radius <= 0.0 {
                return Err(MapError::InvalidField {
                    field,
                    reason: "radius must be greater than zero".into(),
                });
            }
            if let Some(target) = &point.target_id {
                let known = station_ids.contains(target)
                    || self.banquet_tables.iter().any(|t| &t.id == target);
                if !known {
                    return Err(MapError::InvalidField {
                        field,
                        reason: format!(
                            "target_id `{target}` does not match any workstation or table"
                        ),
                    });
                }
            }
        }

        let mut table_ids = HashSet::new();
        for table in &self.banquet_tables {
            if !table_ids.insert(table.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "banquet_table",
                    id: table.id.clone(),
                });
            }
            let field = format!("banquet_tables.{}", table.id);
            check_finite(&field, &table.position)?;
            check_non_negative(&format!("{field}.radius"), table.radius)?;
            if table.radius <= 0.0 {
                return Err(MapError::InvalidField {
                    field,
                    reason: "radius must be greater than zero".into(),
                });
            }
            if table.seats.is_empty() {
                return Err(MapError::InvalidField {
                    field,
                    reason: "table must have at least one seat".into(),
                });
            }
            let mut seat_ids = HashSet::new();
            for seat in &table.seats {
                if !seat_ids.insert(seat.id.clone()) {
                    return Err(MapError::DuplicateId {
                        kind: "seat",
                        id: seat.id.clone(),
                    });
                }
                let seat_field = format!("{field}.seats.{}", seat.id);
                check_finite(&seat_field, &seat.position)?;
                check_finite(&seat_field, &[seat.yaw_deg])?;
                if !self.room.contains_xz(Vec3::from_array(seat.position)) {
                    return Err(MapError::InvalidField {
                        field: seat_field,
                        reason: format!("position {:?} lies outside the room", seat.position),
                    });
                }
            }
        }

        for (i, prop) in self.props.iter().enumerate() {
            if !PROP_KINDS.contains(&prop.kind.as_str()) {
                return Err(MapError::UnknownKind {
                    kind: "prop",
                    value: prop.kind.clone(),
                    allowed: PROP_KINDS.join(", "),
                });
            }
            let field = format!("props[{i}]");
            check_finite(&field, &prop.position)?;
            check_finite(&field, &[prop.yaw_deg, prop.scale])?;
            if prop.scale <= 0.0 {
                return Err(MapError::InvalidField {
                    field,
                    reason: "scale must be greater than zero".into(),
                });
            }
        }

        let mut ambient_ids = HashSet::new();
        for spawn in &self.ambient_spawns {
            if !ambient_ids.insert(spawn.id.clone()) {
                return Err(MapError::DuplicateId {
                    kind: "ambient_spawn",
                    id: spawn.id.clone(),
                });
            }
            if !AMBIENT_NPC_KINDS.contains(&spawn.kind.as_str()) {
                return Err(MapError::UnknownKind {
                    kind: "ambient_spawn",
                    value: spawn.kind.clone(),
                    allowed: AMBIENT_NPC_KINDS.join(", "),
                });
            }
            let field = format!("ambient_spawns.{}", spawn.id);
            check_finite(&field, &spawn.position)?;
            check_finite(&field, &[spawn.yaw_deg, spawn.roam_radius])?;
            if !self.room.contains_xz(Vec3::from_array(spawn.position)) {
                return Err(MapError::InvalidField {
                    field,
                    reason: format!("position {:?} lies outside the room", spawn.position),
                });
            }
            if spawn.roam_radius <= 0.0 {
                return Err(MapError::InvalidField {
                    field,
                    reason: "roam_radius must be greater than zero".into(),
                });
            }
        }

        if !self.allowed_themes.is_empty() {
            let mut theme_ids = HashSet::new();
            for theme in &self.allowed_themes {
                if theme.trim().is_empty() {
                    return Err(MapError::InvalidField {
                        field: "allowed_themes".into(),
                        reason: "theme ids must not be empty".into(),
                    });
                }
                if !theme_ids.insert(theme.clone()) {
                    return Err(MapError::DuplicateId {
                        kind: "theme",
                        id: theme.clone(),
                    });
                }
            }
            if !theme_ids.contains(&self.theme_id) {
                return Err(MapError::InvalidField {
                    field: "allowed_themes".into(),
                    reason: format!(
                        "default theme_id `{}` must be listed in allowed_themes",
                        self.theme_id
                    ),
                });
            }
        }

        if self.allowed_views.is_empty() {
            return Err(MapError::InvalidField {
                field: "allowed_views".into(),
                reason: "at least one view must be allowed".into(),
            });
        }
        for view in &self.allowed_views {
            if !ALLOWED_VIEWS.contains(&view.as_str()) {
                return Err(MapError::UnknownView(view.clone()));
            }
        }
        if !ALLOWED_VIEWS.contains(&self.default_view.as_str()) {
            return Err(MapError::UnknownView(self.default_view.clone()));
        }
        if !self.allowed_views.contains(&self.default_view) {
            return Err(MapError::DefaultViewNotAllowed {
                view: self.default_view.clone(),
            });
        }
        Ok(())
    }

    pub fn default_spawn(&self) -> &SpawnPointDef {
        &self.spawn_points[0]
    }

    pub fn spawn_point(&self, id: &str) -> Option<&SpawnPointDef> {
        self.spawn_points.iter().find(|s| s.id == id)
    }

    pub fn workstation(&self, id: &str) -> Option<&WorkstationDef> {
        self.workstations.iter().find(|w| w.id == id)
    }

    pub fn interaction_point(&self, id: &str) -> Option<&InteractionPointDef> {
        self.interaction_points.iter().find(|p| p.id == id)
    }

    pub fn table(&self, id: &str) -> Option<&BanquetTableDef> {
        self.banquet_tables.iter().find(|t| t.id == id)
    }

    pub fn region(&self, id: &str) -> Option<&RegionDef> {
        self.regions.iter().find(|region| region.id == id)
    }

    pub fn region_ids(&self) -> Vec<String> {
        self.regions
            .iter()
            .map(|region| region.id.clone())
            .collect()
    }

    /// First region containing the point (map order is authoritative).
    pub fn region_id_at(&self, point: Vec3) -> Option<&str> {
        self.regions
            .iter()
            .find(|region| region.contains_xz(point))
            .map(|region| region.id.as_str())
    }

    pub fn region_id_at_or_default(&self, point: Vec3) -> String {
        self.region_id_at(point)
            .map(str::to_string)
            .unwrap_or_else(|| "default".to_string())
    }

    pub fn allowed_views_fmt(&self) -> String {
        self.allowed_views.join(", ")
    }

    /// Selectable theme ids, falling back to `[theme_id]` when unset.
    pub fn available_themes(&self) -> Vec<String> {
        if self.allowed_themes.is_empty() {
            vec![self.theme_id.clone()]
        } else {
            self.allowed_themes.clone()
        }
    }

    pub fn allows_theme(&self, id: &str) -> bool {
        if self.allowed_themes.is_empty() {
            id == self.theme_id
        } else {
            self.allowed_themes.iter().any(|theme| theme == id)
        }
    }
}

impl fmt::Display for MapDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (`{}`, theme `{}`, {} workstations, {} tables)",
            self.name,
            self.map_id,
            self.theme_id,
            self.workstations.len(),
            self.banquet_tables.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_json() -> String {
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../maps/basic_kitchen.json"
        ))
        .expect("maps/basic_kitchen.json must exist")
    }

    #[test]
    fn basic_kitchen_map_is_valid() {
        let map = MapDefinition::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../maps/basic_kitchen.json"
        ))
        .unwrap();
        assert_eq!(map.schema, MAP_SCHEMA);
        assert_eq!(map.map_id, "basic_kitchen");
        assert_eq!(map.default_view, "third_person");
        assert_eq!(map.allowed_views.len(), 3);
        assert!(map.workstation("stove").is_some());
        assert!(map.workstation("prep_table").is_some());
        assert!(map.workstation("pantry").is_some());
        assert!(map.workstation("serving_counter").is_some());
        assert_eq!(map.banquet_tables.len(), 1);
        assert_eq!(map.regions.len(), 3);
        assert!(map.default_spawn().position[2] > 0.0);
        assert_eq!(
            map.available_themes(),
            vec!["default", "farm_banquet", "tang_banquet", "night_market"]
        );
        assert!(map.allows_theme("farm_banquet"));
        assert!(!map.allows_theme("cyber_banquet"));
    }

    #[test]
    fn banquet_hall_is_zoned_and_has_ambient_spawns() {
        let map = MapDefinition::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../maps/banquet_hall.json"
        ))
        .unwrap();
        assert_eq!(map.map_id, "banquet_hall");
        assert_eq!(map.theme_id, "tang_banquet");
        assert!(map.region_ids().len() >= 8);
        assert_eq!(map.region("courtyard").unwrap().kind, "courtyard");
        assert_eq!(map.region("private_room").unwrap().kind, "private_room");
        assert_eq!(map.region("viewing").unwrap().kind, "viewing");
        assert_eq!(map.region("market").unwrap().kind, "market");
        assert_eq!(
            map.region_id_at(Vec3::new(22.0, 0.0, -10.0)),
            Some("courtyard")
        );
        assert_eq!(
            map.region_id_at(Vec3::new(0.0, 0.0, 0.0)),
            Some("dining_main")
        );
        assert_eq!(map.ambient_spawns.len(), 48);
        assert!(map
            .ambient_spawns
            .iter()
            .all(|spawn| AMBIENT_NPC_KINDS.contains(&spawn.kind.as_str())));
        assert!(map.banquet_tables.len() >= 12);
        assert!(map.spawn_points.len() >= 60);
    }

    #[test]
    fn ambient_spawn_validation_rejects_bad_entries() {
        let json = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../maps/banquet_hall.json"
        ))
        .unwrap();
        let map: MapDefinition = serde_json::from_str(&json).unwrap();

        let mut bad_kind = map.clone();
        bad_kind.ambient_spawns[0].kind = "referee".into();
        assert!(matches!(
            bad_kind.validate(),
            Err(MapError::UnknownKind {
                kind: "ambient_spawn",
                ..
            })
        ));

        let mut dup = map.clone();
        let copy = dup.ambient_spawns[0].clone();
        dup.ambient_spawns.push(copy);
        assert!(matches!(
            dup.validate(),
            Err(MapError::DuplicateId {
                kind: "ambient_spawn",
                ..
            })
        ));

        let mut outside = map.clone();
        outside.ambient_spawns[0].position = [999.0, 0.0, 0.0];
        assert!(matches!(
            outside.validate(),
            Err(MapError::InvalidField { .. })
        ));

        let mut zero_roam = map;
        zero_roam.ambient_spawns[0].roam_radius = 0.0;
        assert!(matches!(
            zero_roam.validate(),
            Err(MapError::InvalidField { .. })
        ));
    }

    #[test]
    fn allowed_themes_are_validated() {
        let map: MapDefinition = serde_json::from_str(&sample_json()).unwrap();
        let mut dup = map.clone();
        dup.allowed_themes.push("default".into());
        assert!(matches!(
            dup.validate(),
            Err(MapError::DuplicateId { kind: "theme", .. })
        ));
        let mut without_default = map.clone();
        without_default
            .allowed_themes
            .retain(|theme| theme != "default");
        assert!(matches!(
            without_default.validate(),
            Err(MapError::InvalidField { .. })
        ));
        let mut empty_id = map.clone();
        empty_id.allowed_themes.push(" ".into());
        assert!(matches!(
            empty_id.validate(),
            Err(MapError::InvalidField { .. })
        ));
        let mut fallback = map;
        fallback.allowed_themes.clear();
        fallback.validate().unwrap();
        assert_eq!(fallback.available_themes(), vec!["default"]);
        assert!(fallback.allows_theme("default"));
        assert!(!fallback.allows_theme("farm_banquet"));
    }

    #[test]
    fn wrong_schema_is_rejected_with_clear_error() {
        let json = sample_json().replace("mhqs.map.v1", "mhqs.map.v0");
        let err = MapDefinition::from_json(&json).unwrap_err();
        assert_eq!(
            err.to_string(),
            "unsupported map schema `mhqs.map.v0`, expected `mhqs.map.v1`"
        );
    }

    #[test]
    fn duplicate_ids_and_unknown_kinds_are_rejected() {
        let map: MapDefinition = serde_json::from_str(&sample_json()).unwrap();
        let mut dup = map.clone();
        dup.workstations.push(dup.workstations[0].clone());
        assert!(matches!(
            dup.validate(),
            Err(MapError::DuplicateId {
                kind: "workstation",
                ..
            })
        ));

        let mut bad_kind = map.clone();
        bad_kind.workstations[0].kind = "teleporter".into();
        let err = bad_kind.validate().unwrap_err();
        assert!(matches!(
            err,
            MapError::UnknownKind {
                kind: "workstation",
                ..
            }
        ));

        let mut bad_table = map.clone();
        bad_table.banquet_tables[0].seats[0].id = bad_table.banquet_tables[0].seats[1].id.clone();
        assert!(matches!(
            bad_table.validate(),
            Err(MapError::DuplicateId { kind: "seat", .. })
        ));
    }

    #[test]
    fn invalid_views_and_geometry_are_rejected() {
        let map: MapDefinition = serde_json::from_str(&sample_json()).unwrap();

        let mut bad_view = map.clone();
        bad_view.allowed_views.push("isometric_4d".into());
        assert!(matches!(bad_view.validate(), Err(MapError::UnknownView(_))));

        let mut bad_default = map.clone();
        bad_default.allowed_views = vec!["first_person".into()];
        assert!(matches!(
            bad_default.validate(),
            Err(MapError::DefaultViewNotAllowed { .. })
        ));

        let mut bad_room = map.clone();
        bad_room.room.max[0] = bad_room.room.min[0] - 1.0;
        let err = bad_room.validate().unwrap_err();
        assert!(err.to_string().contains("room"));

        let mut nan = map.clone();
        nan.spawn_points[0].position[0] = f32::NAN;
        assert!(matches!(nan.validate(), Err(MapError::InvalidField { .. })));

        let mut no_spawn = map;
        no_spawn.spawn_points.clear();
        assert!(no_spawn.validate().is_err());
    }

    #[test]
    fn missing_required_field_reports_parse_error() {
        let json = r#"{"schema":"mhqs.map.v1","map_id":"x"}"#;
        let err = MapDefinition::from_json(json).unwrap_err();
        assert!(matches!(err, MapError::Parse(_)));
    }
}
