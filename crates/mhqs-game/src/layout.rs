// SPDX-License-Identifier: Apache-2.0
//! Shared kitchen layout metrics: station dimensions and collision boxes
//! derived from the map definition. Used by both the simulation and the
//! client mesh builder so gameplay and visuals agree.

use glam::Vec3;
use mhqs_physics::Aabb;
use mhqs_scene::{MapDefinition, WorkstationDef};

/// Full extents (width, height, depth) of each workstation kind.
pub fn station_size(kind: &str) -> Vec3 {
    match kind {
        "pantry" => Vec3::new(2.0, 2.2, 0.8),
        "prep_table" => Vec3::new(2.2, 0.95, 1.0),
        "stove" => Vec3::new(2.4, 1.0, 1.0),
        "serving_counter" => Vec3::new(0.9, 1.0, 2.6),
        _ => Vec3::new(1.0, 1.0, 1.0),
    }
}

/// Height of the work surface (top) for each station kind.
pub fn station_top(kind: &str) -> f32 {
    match kind {
        "pantry" => 2.2,
        "prep_table" => 0.95,
        "stove" => 1.0,
        "serving_counter" => 1.0,
        _ => 1.0,
    }
}

/// Axis-aligned box of a workstation in world space.
pub fn station_aabb(station: &WorkstationDef) -> Aabb {
    let size = station_size(&station.kind);
    let center = Vec3::from_array(station.position) + Vec3::Y * (size.y * 0.5);
    Aabb::from_center_half(center, size * 0.5)
}

/// Radius of the dining table top.
pub const TABLE_TOP_RADIUS: f32 = 1.25;
/// Collision half-extent of the central dining table.
pub const TABLE_COLLIDER_HALF: f32 = 1.05;
/// Height of the dining table top surface.
pub const TABLE_HEIGHT: f32 = 0.78;
/// Height of a stool seat surface.
pub const SEAT_HEIGHT: f32 = 0.46;
/// Wall collider thickness.
pub const WALL_THICKNESS: f32 = 0.25;

/// Build the static collision boxes for a map: walls, workstations, dining
/// tables and the plant props.
pub fn build_colliders(map: &MapDefinition) -> Vec<Aabb> {
    let mut colliders = Vec::new();
    let min = map.room.min_vec();
    let max = map.room.max_vec();

    // Room walls (inner faces sit on the room boundary).
    colliders.push(Aabb::new(
        Vec3::new(min.x - 0.5, 0.0, min.z - 0.3),
        Vec3::new(max.x + 0.5, max.y, min.z + WALL_THICKNESS),
    ));
    colliders.push(Aabb::new(
        Vec3::new(min.x - 0.5, 0.0, max.z - WALL_THICKNESS),
        Vec3::new(max.x + 0.5, max.y, max.z + 0.3),
    ));
    colliders.push(Aabb::new(
        Vec3::new(min.x - 0.3, 0.0, min.z - 0.3),
        Vec3::new(min.x + WALL_THICKNESS, max.y, max.z + 0.3),
    ));
    colliders.push(Aabb::new(
        Vec3::new(max.x - WALL_THICKNESS, 0.0, min.z - 0.3),
        Vec3::new(max.x + 0.3, max.y, max.z + 0.3),
    ));

    for station in &map.workstations {
        colliders.push(station_aabb(station));
    }

    for table in &map.banquet_tables {
        let center = Vec3::from_array(table.position);
        colliders.push(Aabb::new(
            Vec3::new(
                center.x - TABLE_COLLIDER_HALF,
                0.0,
                center.z - TABLE_COLLIDER_HALF,
            ),
            Vec3::new(
                center.x + TABLE_COLLIDER_HALF,
                TABLE_HEIGHT,
                center.z + TABLE_COLLIDER_HALF,
            ),
        ));
    }

    for prop in &map.props {
        if prop.kind == "plant" {
            let center = Vec3::from_array(prop.position);
            colliders.push(Aabb::new(
                center - Vec3::new(0.4, 0.0, 0.4),
                center + Vec3::new(0.4, 1.2, 0.4),
            ));
        }
    }

    colliders
}

#[cfg(test)]
mod tests {
    use super::*;
    use mhqs_physics::PlayerBody;
    use std::path::PathBuf;

    fn map() -> MapDefinition {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
    }

    #[test]
    fn colliders_block_movement_into_furniture_and_walls() {
        let map = map();
        let colliders = build_colliders(&map);
        let body = PlayerBody::default();
        let start = Vec3::new(0.0, 0.0, 1.5);
        // Free standing spot must not collide.
        assert!(!mhqs_physics::move_and_slide_xz(start, Vec3::ZERO, &body, &colliders).collided_x);
        // Walking far north stops at the stove/wall instead of leaving the room.
        let mut pos = start;
        for _ in 0..200 {
            pos =
                mhqs_physics::move_and_slide_xz(pos, Vec3::new(0.0, 0.0, -0.1), &body, &colliders)
                    .position;
        }
        assert!(pos.z > map.room.min[2], "player escaped the room: {pos:?}");
        // Walking south stops before the wall.
        let mut pos = Vec3::new(-3.0, 0.0, 4.0);
        for _ in 0..200 {
            pos = mhqs_physics::move_and_slide_xz(pos, Vec3::new(0.0, 0.0, 0.1), &body, &colliders)
                .position;
        }
        assert!(
            pos.z < map.room.max[2] - 0.1,
            "player walked through south wall: {pos:?}"
        );
    }

    #[test]
    fn all_interaction_points_are_reachable_standing_spots() {
        let map = map();
        let colliders = build_colliders(&map);
        let body = PlayerBody::default();
        for point in &map.interaction_points {
            let p = Vec3::from_array(point.position);
            // Try a ring of candidate standing spots at the point's radius bounds.
            let mut reachable = false;
            for ring in [0.4f32, 0.6, 0.8] {
                for step in 0..16 {
                    let angle = step as f32 / 16.0 * std::f32::consts::TAU;
                    let candidate =
                        Vec3::new(p.x + angle.cos() * ring, 0.0, p.z + angle.sin() * ring);
                    let moved =
                        mhqs_physics::move_and_slide_xz(candidate, Vec3::ZERO, &body, &colliders);
                    if moved.position.distance(candidate) < 1e-3
                        && candidate.distance(p) <= point.radius
                        && map.room.contains_xz(candidate)
                    {
                        reachable = true;
                        break;
                    }
                }
                if reachable {
                    break;
                }
            }
            assert!(
                reachable,
                "interaction point {} at {:?} is unreachable",
                point.id, point.position
            );
        }
    }
}
