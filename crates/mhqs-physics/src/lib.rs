// SPDX-License-Identifier: Apache-2.0
//! Minimal deterministic physics: AABBs, capsule-vs-box XZ movement, raycasts,
//! and trigger volumes.

use std::collections::BTreeSet;

use glam::Vec3;

/// Axis-aligned bounding box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self {
            min: min.min(max),
            max: min.max(max),
        }
    }

    pub fn from_center_half(center: Vec3, half: Vec3) -> Self {
        Self {
            min: center - half,
            max: center + half,
        }
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn half_extents(&self) -> Vec3 {
        (self.max - self.min) * 0.5
    }

    pub fn expanded(&self, margin: f32) -> Self {
        Self {
            min: self.min - Vec3::splat(margin),
            max: self.max + Vec3::splat(margin),
        }
    }

    pub fn contains_point(&self, point: Vec3) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
            && point.z >= self.min.z
            && point.z <= self.max.z
    }

    pub fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    /// Horizontal (XZ) overlap with an optional vertical overlap test.
    pub fn overlaps_xz(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }
}

/// Player collision shape: vertical capsule approximated as a cylinder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerBody {
    pub radius: f32,
    pub height: f32,
    pub step_height: f32,
}

impl Default for PlayerBody {
    fn default() -> Self {
        Self {
            radius: 0.35,
            height: 1.35,
            step_height: 0.05,
        }
    }
}

impl PlayerBody {
    pub fn aabb(&self, feet: Vec3) -> Aabb {
        Aabb {
            min: Vec3::new(feet.x - self.radius, feet.y, feet.z - self.radius),
            max: Vec3::new(
                feet.x + self.radius,
                feet.y + self.height,
                feet.z + self.radius,
            ),
        }
    }
}

/// Outcome of a movement step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveResult {
    pub position: Vec3,
    pub collided_x: bool,
    pub collided_z: bool,
}

const SKIN: f32 = 1e-4;

fn overlaps_y(feet_y: f32, body: &PlayerBody, collider: &Aabb) -> bool {
    collider.max.y > feet_y + body.step_height && collider.min.y < feet_y + body.height
}

fn resolve_axis_1d(start: f32, delta: f32, ex_min: f32, ex_max: f32, collided: &mut bool) -> f32 {
    let mut allowed = delta;
    if delta > 0.0 && start <= ex_min + SKIN && start + allowed > ex_min {
        allowed = (ex_min - start).max(0.0);
        *collided = true;
    } else if delta < 0.0 && start >= ex_max - SKIN && start + allowed < ex_max {
        allowed = (ex_max - start).min(0.0);
        *collided = true;
    }
    allowed
}

/// Move a player body along XZ with swept, axis-separated collision
/// resolution. Blocked axes stop at the contact boundary and the other axis
/// keeps moving, which slides the body along walls and furniture.
pub fn move_and_slide_xz(
    start: Vec3,
    delta: Vec3,
    body: &PlayerBody,
    colliders: &[Aabb],
) -> MoveResult {
    let mut position = start;
    let mut collided_x = false;
    let mut collided_z = false;

    // X axis: only colliders overlapping the Z span and Y span block.
    if delta.x != 0.0 {
        let mut allowed = delta.x;
        for collider in colliders {
            if !overlaps_y(start.y, body, collider) {
                continue;
            }
            if start.z + body.radius <= collider.min.z + SKIN
                || start.z - body.radius >= collider.max.z - SKIN
            {
                continue;
            }
            allowed = resolve_axis_1d(
                start.x,
                allowed,
                collider.min.x - body.radius,
                collider.max.x + body.radius,
                &mut collided_x,
            );
        }
        position.x += allowed;
    }

    // Z axis: uses the already-resolved X position so contact with a wall face
    // does not block sliding along that wall.
    if delta.z != 0.0 {
        let mut allowed = delta.z;
        for collider in colliders {
            if !overlaps_y(start.y, body, collider) {
                continue;
            }
            if position.x + body.radius <= collider.min.x + SKIN
                || position.x - body.radius >= collider.max.x - SKIN
            {
                continue;
            }
            allowed = resolve_axis_1d(
                start.z,
                allowed,
                collider.min.z - body.radius,
                collider.max.z + body.radius,
                &mut collided_z,
            );
        }
        position.z += allowed;
    }

    MoveResult {
        position,
        collided_x,
        collided_z,
    }
}

/// A ray with a normalized direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Self {
        let direction = direction.normalize_or_zero();
        Self { origin, direction }
    }

    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub collider: usize,
}

/// Slab-method ray/AABB intersection. Returns `(distance, normal)` when hit.
pub fn raycast_aabb(ray: &Ray, aabb: &Aabb) -> Option<(f32, Vec3)> {
    if ray.direction.length_squared() < 1e-12 {
        return None;
    }
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    let mut normal = Vec3::ZERO;
    let axes = [
        (
            ray.origin.x,
            ray.direction.x,
            aabb.min.x,
            aabb.max.x,
            Vec3::X,
        ),
        (
            ray.origin.y,
            ray.direction.y,
            aabb.min.y,
            aabb.max.y,
            Vec3::Y,
        ),
        (
            ray.origin.z,
            ray.direction.z,
            aabb.min.z,
            aabb.max.z,
            Vec3::Z,
        ),
    ];
    for (origin, dir, min, max, axis) in axes {
        if dir.abs() < 1e-8 {
            if origin < min || origin > max {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir;
        let mut t1 = (min - origin) * inv;
        let mut t2 = (max - origin) * inv;
        let mut axis_normal = -axis;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
            axis_normal = axis;
        }
        if t1 > tmin {
            tmin = t1;
            normal = axis_normal;
        }
        if t2 < tmax {
            tmax = t2;
        }
        if tmin > tmax {
            return None;
        }
    }
    if tmax < 0.0 {
        return None;
    }
    if tmin >= 0.0 {
        Some((tmin, normal))
    } else {
        // Ray starts inside the box.
        Some((0.0, -ray.direction))
    }
}

/// Nearest hit among colliders within `max_distance`.
pub fn raycast_any(ray: &Ray, colliders: &[Aabb], max_distance: f32) -> Option<RayHit> {
    let mut best: Option<RayHit> = None;
    for (index, aabb) in colliders.iter().enumerate() {
        if let Some((distance, normal)) = raycast_aabb(ray, aabb) {
            if distance <= max_distance && best.map(|hit| distance < hit.distance).unwrap_or(true) {
                best = Some(RayHit {
                    distance,
                    point: ray.at(distance),
                    normal,
                    collider: index,
                });
            }
        }
    }
    best
}

use mhqs_core::Entity;

/// A named trigger box in the world.
#[derive(Debug, Clone)]
pub struct TriggerVolume {
    pub id: String,
    pub aabb: Aabb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerPhase {
    Enter,
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerEvent {
    pub volume: String,
    pub entity: Entity,
    pub phase: TriggerPhase,
}

/// Tracks which entities are inside which trigger volumes and emits enter/exit events.
#[derive(Debug, Default)]
pub struct TriggerTracker {
    occupied: BTreeSet<(String, Entity)>,
}

impl TriggerTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Update membership for one entity and return enter/exit events in deterministic order.
    pub fn update(
        &mut self,
        entity: Entity,
        position: Vec3,
        volumes: &[TriggerVolume],
    ) -> Vec<TriggerEvent> {
        let mut events = Vec::new();
        for volume in volumes {
            let key = (volume.id.clone(), entity);
            let inside = volume.aabb.contains_point(position);
            let was_inside = self.occupied.contains(&key);
            match (was_inside, inside) {
                (false, true) => {
                    self.occupied.insert(key);
                    events.push(TriggerEvent {
                        volume: volume.id.clone(),
                        entity,
                        phase: TriggerPhase::Enter,
                    });
                }
                (true, false) => {
                    self.occupied.remove(&key);
                    events.push(TriggerEvent {
                        volume: volume.id.clone(),
                        entity,
                        phase: TriggerPhase::Exit,
                    });
                }
                _ => {}
            }
        }
        events
    }

    /// Remove an entity, emitting exit events for any volumes it occupied.
    pub fn forget_entity(&mut self, entity: Entity) -> Vec<String> {
        let keys: Vec<(String, Entity)> = self
            .occupied
            .iter()
            .filter(|(_, e)| *e == entity)
            .cloned()
            .collect();
        for key in &keys {
            self.occupied.remove(key);
        }
        keys.into_iter().map(|(volume, _)| volume).collect()
    }

    pub fn is_inside(&self, volume: &str, entity: Entity) -> bool {
        self.occupied.contains(&(volume.to_string(), entity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall() -> Aabb {
        Aabb::new(Vec3::new(2.0, 0.0, -5.0), Vec3::new(2.5, 3.0, 5.0))
    }

    #[test]
    fn aabb_basics() {
        let a = Aabb::new(Vec3::new(1.0, 3.0, 2.0), Vec3::new(-1.0, 1.0, 0.0));
        assert_eq!(a.min, Vec3::new(-1.0, 1.0, 0.0));
        assert_eq!(a.max, Vec3::new(1.0, 3.0, 2.0));
        assert_eq!(a.center(), Vec3::new(0.0, 2.0, 1.0));
        assert!(a.contains_point(Vec3::new(0.0, 2.0, 1.0)));
        assert!(!a.contains_point(Vec3::new(1.5, 2.0, 1.0)));
        assert!(a.intersects(&a.expanded(0.1)));
    }

    #[test]
    fn movement_stops_at_wall_and_slides() {
        let body = PlayerBody::default();
        let colliders = [wall()];
        // Moving straight into the wall stops at x = 2.0 - radius.
        let result = move_and_slide_xz(Vec3::ZERO, Vec3::new(3.0, 0.0, 0.0), &body, &colliders);
        assert!(result.collided_x);
        assert!(!result.collided_z);
        assert!((result.position.x - (2.0 - body.radius)).abs() < 0.01);
        // Diagonal into the wall slides along Z.
        let slide = move_and_slide_xz(
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(1.5, 0.0, 2.0),
            &body,
            &colliders,
        );
        assert!(slide.collided_x);
        assert!(!slide.collided_z);
        assert!((slide.position.z - 2.0).abs() < 1e-4);
    }

    #[test]
    fn movement_is_free_without_colliders() {
        let body = PlayerBody::default();
        let result = move_and_slide_xz(Vec3::ZERO, Vec3::new(1.0, 0.0, -2.0), &body, &[]);
        assert_eq!(result.position, Vec3::new(1.0, 0.0, -2.0));
        assert!(!result.collided_x && !result.collided_z);
    }

    #[test]
    fn movement_allows_walking_over_low_obstacles() {
        let body = PlayerBody::default();
        let low = Aabb::new(Vec3::new(1.0, 0.0, -1.0), Vec3::new(2.0, 0.02, 1.0));
        let result = move_and_slide_xz(Vec3::ZERO, Vec3::new(1.5, 0.0, 0.0), &body, &[low]);
        assert!(
            !result.collided_x,
            "obstacle lower than step height must not block"
        );
        assert!((result.position.x - 1.5).abs() < 1e-4);
    }

    #[test]
    fn raycasts_hit_nearest_box() {
        let near = Aabb::new(Vec3::new(1.0, -1.0, -1.0), Vec3::new(2.0, 1.0, 1.0));
        let far = Aabb::new(Vec3::new(4.0, -1.0, -1.0), Vec3::new(5.0, 1.0, 1.0));
        let ray = Ray::new(Vec3::ZERO, Vec3::X);
        let hit = raycast_any(&ray, &[far, near], 10.0).unwrap();
        assert_eq!(hit.collider, 1);
        assert!((hit.distance - 1.0).abs() < 1e-5);
        assert_eq!(hit.normal, Vec3::NEG_X);
        assert_eq!(hit.point, Vec3::new(1.0, 0.0, 0.0));
        assert!(raycast_any(&ray, &[far, near], 0.5).is_none());
        let miss = Ray::new(Vec3::new(0.0, 5.0, 0.0), Vec3::X);
        assert!(raycast_any(&miss, &[far, near], 10.0).is_none());
    }

    #[test]
    fn triggers_emit_enter_and_exit_once() {
        let mut tracker = TriggerTracker::new();
        let e = Entity::from_parts(1, 1);
        let volumes = vec![TriggerVolume {
            id: "kitchen".into(),
            aabb: Aabb::new(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)),
        }];
        assert!(tracker
            .update(e, Vec3::new(2.0, 0.0, 0.0), &volumes)
            .is_empty());
        let inside = tracker.update(e, Vec3::new(0.5, 0.0, 0.5), &volumes);
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].phase, TriggerPhase::Enter);
        assert!(tracker.is_inside("kitchen", e));
        assert!(tracker
            .update(e, Vec3::new(0.6, 0.0, 0.5), &volumes)
            .is_empty());
        let outside = tracker.update(e, Vec3::new(2.0, 0.0, 0.0), &volumes);
        assert_eq!(outside[0].phase, TriggerPhase::Exit);
        assert!(!tracker.is_inside("kitchen", e));
        tracker.update(e, Vec3::ZERO, &volumes);
        assert_eq!(tracker.forget_entity(e), vec!["kitchen".to_string()]);
        assert!(!tracker.is_inside("kitchen", e));
    }
}
