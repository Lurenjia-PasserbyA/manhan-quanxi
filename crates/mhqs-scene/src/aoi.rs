// SPDX-License-Identifier: Apache-2.0
//! Area-of-interest uniform grid over the horizontal (XZ) plane.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::Vec3;
use mhqs_core::Entity;

type CellKey = (i32, i32);

/// Uniform grid for fast radius queries. Iteration order is deterministic
/// because cells and entities are kept in ordered collections.
#[derive(Debug, Clone)]
pub struct AoiGrid {
    cell_size: f32,
    cells: BTreeMap<CellKey, BTreeSet<Entity>>,
    entity_cells: HashMap<Entity, CellKey>,
    entity_positions: HashMap<Entity, Vec3>,
}

impl AoiGrid {
    pub fn new(cell_size: f32) -> Self {
        assert!(cell_size > 0.0 && cell_size.is_finite());
        Self {
            cell_size,
            cells: BTreeMap::new(),
            entity_cells: HashMap::new(),
            entity_positions: HashMap::new(),
        }
    }

    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    pub fn cell_coords(&self, position: Vec3) -> CellKey {
        (
            (position.x / self.cell_size).floor() as i32,
            (position.z / self.cell_size).floor() as i32,
        )
    }

    /// Insert or move an entity to its current cell.
    pub fn insert(&mut self, entity: Entity, position: Vec3) {
        if self.entity_cells.contains_key(&entity) {
            self.update(entity, position);
            return;
        }
        let key = self.cell_coords(position);
        self.cells.entry(key).or_default().insert(entity);
        self.entity_cells.insert(entity, key);
        self.entity_positions.insert(entity, position);
    }

    /// Update an entity's position, moving it between cells if needed.
    pub fn update(&mut self, entity: Entity, position: Vec3) {
        let new_key = self.cell_coords(position);
        match self.entity_cells.get(&entity).copied() {
            Some(old_key) if old_key == new_key => {
                self.entity_positions.insert(entity, position);
            }
            Some(old_key) => {
                if let Some(set) = self.cells.get_mut(&old_key) {
                    set.remove(&entity);
                    if set.is_empty() {
                        self.cells.remove(&old_key);
                    }
                }
                self.cells.entry(new_key).or_default().insert(entity);
                self.entity_cells.insert(entity, new_key);
                self.entity_positions.insert(entity, position);
            }
            None => self.insert(entity, position),
        }
    }

    pub fn remove(&mut self, entity: Entity) -> Option<Vec3> {
        let position = self.entity_positions.remove(&entity)?;
        if let Some(key) = self.entity_cells.remove(&entity) {
            if let Some(set) = self.cells.get_mut(&key) {
                set.remove(&entity);
                if set.is_empty() {
                    self.cells.remove(&key);
                }
            }
        }
        Some(position)
    }

    pub fn position(&self, entity: Entity) -> Option<Vec3> {
        self.entity_positions.get(&entity).copied()
    }

    pub fn len(&self) -> usize {
        self.entity_positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entity_positions.is_empty()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Return all entities within `radius` of `center`, measured on the XZ plane.
    /// Results are sorted by entity handle for deterministic iteration.
    pub fn query_radius(&self, center: Vec3, radius: f32) -> Vec<Entity> {
        if radius < 0.0 {
            return Vec::new();
        }
        let min = Vec3::new(center.x - radius, 0.0, center.z - radius);
        let max = Vec3::new(center.x + radius, 0.0, center.z + radius);
        let radius_sq = radius * radius;
        let mut result = Vec::new();
        for entity in self.query_aabb(min, max) {
            if let Some(pos) = self.entity_positions.get(&entity) {
                let dx = pos.x - center.x;
                let dz = pos.z - center.z;
                if dx * dx + dz * dz <= radius_sq {
                    result.push(entity);
                }
            }
        }
        result.sort();
        result
    }

    /// Return all entities whose cell intersects the given AABB, sorted.
    pub fn query_aabb(&self, min: Vec3, max: Vec3) -> Vec<Entity> {
        let (min_x, min_z) = self.cell_coords(min);
        let (max_x, max_z) = self.cell_coords(max);
        let mut result = BTreeSet::new();
        for x in min_x..=max_x {
            for z in min_z..=max_z {
                if let Some(set) = self.cells.get(&(x, z)) {
                    result.extend(set.iter().copied());
                }
            }
        }
        result.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn entity(index: u32) -> Entity {
        Entity::from_parts(index, 1)
    }

    #[test]
    fn negative_coordinates_and_cells() {
        let mut grid = AoiGrid::new(4.0);
        assert_eq!(grid.cell_coords(Vec3::new(0.0, 0.0, 0.0)), (0, 0));
        assert_eq!(grid.cell_coords(Vec3::new(-0.1, 0.0, -0.1)), (-1, -1));
        assert_eq!(grid.cell_coords(Vec3::new(3.9, 0.0, 4.0)), (0, 1));
        let e = entity(1);
        grid.insert(e, Vec3::new(-2.0, 0.0, -2.0));
        assert_eq!(grid.cell_coords(grid.position(e).unwrap()), (-1, -1));
    }

    #[test]
    fn radius_query_is_exact_and_sorted() {
        let mut grid = AoiGrid::new(2.0);
        let a = entity(5);
        let b = entity(2);
        let c = entity(9);
        grid.insert(a, Vec3::new(0.0, 0.0, 0.0));
        grid.insert(b, Vec3::new(1.5, 0.0, 0.0));
        grid.insert(c, Vec3::new(5.0, 0.0, 0.0));
        let found = grid.query_radius(Vec3::ZERO, 2.0);
        assert_eq!(found, vec![b, a], "sorted by handle, excludes far entity");
        assert_eq!(grid.query_radius(Vec3::new(5.0, 0.0, 0.0), 0.5), vec![c]);
        assert!(grid.query_radius(Vec3::ZERO, -1.0).is_empty());
    }

    #[test]
    fn update_moves_between_cells_and_remove_cleans_up() {
        let mut grid = AoiGrid::new(2.0);
        let e = entity(1);
        grid.insert(e, Vec3::new(0.5, 0.0, 0.5));
        assert_eq!(grid.cell_count(), 1);
        grid.update(e, Vec3::new(10.5, 0.0, 10.5));
        assert_eq!(grid.cell_count(), 1);
        assert_eq!(grid.cell_coords(grid.position(e).unwrap()), (5, 5));
        assert!(grid.query_radius(Vec3::ZERO, 1.0).is_empty());
        assert_eq!(grid.query_radius(Vec3::new(10.5, 0.0, 10.5), 0.1), vec![e]);
        grid.remove(e);
        assert!(grid.is_empty());
        assert_eq!(grid.cell_count(), 0);
    }

    #[test]
    fn large_radius_spans_multiple_cells() {
        let mut grid = AoiGrid::new(1.0);
        for i in 0..10 {
            grid.insert(entity(i), Vec3::new(i as f32 * 0.5, 0.0, 0.0));
        }
        let found = grid.query_radius(Vec3::ZERO, 2.25);
        assert_eq!(found.len(), 5);
    }
}
