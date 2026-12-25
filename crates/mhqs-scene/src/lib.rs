// SPDX-License-Identifier: Apache-2.0
//! Scene layer: transform hierarchy, scene graph, AOI grid and map definitions.

pub mod aoi;
pub mod graph;
pub mod map;
pub mod transform;

pub use aoi::AoiGrid;
pub use graph::{
    despawn_node, global_transform, register as register_scene, set_parent, spawn_node,
    update_transforms, GlobalTransform, SceneError, SceneNode,
};
pub use map::{
    AmbientSpawnDef, BanquetTableDef, InteractionPointDef, MapDefinition, MapError, PropDef,
    RegionDef, RoomDef, SeatDef, SpawnPointDef, WorkstationDef, AMBIENT_NPC_KINDS, REGION_KINDS,
};
pub use transform::Transform;
