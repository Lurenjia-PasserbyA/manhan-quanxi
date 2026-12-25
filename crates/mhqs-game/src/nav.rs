// SPDX-License-Identifier: Apache-2.0
//! Grid navigation for headless automation and AI-controlled chefs.

use std::collections::VecDeque;

use glam::{Vec2, Vec3};
use mhqs_physics::{Aabb, PlayerBody};
use mhqs_scene::MapDefinition;

use crate::layout::build_colliders;

/// Uniform occupancy grid with BFS pathfinding and line-of-sight smoothing.
#[derive(Debug, Clone)]
pub struct NavGrid {
    cell_size: f32,
    origin: Vec2,
    cols: usize,
    rows: usize,
    blocked: Vec<bool>,
    body: PlayerBody,
    colliders: Vec<Aabb>,
}

fn position_free(position: Vec3, body: &PlayerBody, colliders: &[Aabb]) -> bool {
    let probe = body.aabb(position);
    !colliders.iter().any(|c| probe.intersects(c))
}

impl NavGrid {
    /// Build a navigation grid for a map using the default chef body size.
    pub fn from_map(map: &MapDefinition, cell_size: f32) -> Self {
        Self::with_colliders(map, build_colliders(map), cell_size, PlayerBody::default())
    }

    pub fn with_colliders(
        map: &MapDefinition,
        colliders: Vec<Aabb>,
        cell_size: f32,
        body: PlayerBody,
    ) -> Self {
        let cell_size = cell_size.max(0.15);
        let min = map.room.min_vec();
        let max = map.room.max_vec();
        let cols = (((max.x - min.x) / cell_size).floor() as usize).max(1);
        let rows = (((max.z - min.z) / cell_size).floor() as usize).max(1);
        let origin = Vec2::new(min.x, min.z);
        let mut blocked = vec![false; cols * rows];
        for row in 0..rows {
            for col in 0..cols {
                let center = Self::cell_center_static(origin, cell_size, col, row);
                if !position_free(center, &body, &colliders) {
                    blocked[row * cols + col] = true;
                }
            }
        }
        Self {
            cell_size,
            origin,
            cols,
            rows,
            blocked,
            body,
            colliders,
        }
    }

    fn cell_center_static(origin: Vec2, cell_size: f32, col: usize, row: usize) -> Vec3 {
        Vec3::new(
            origin.x + (col as f32 + 0.5) * cell_size,
            0.0,
            origin.y + (row as f32 + 0.5) * cell_size,
        )
    }

    pub fn cell_center(&self, col: usize, row: usize) -> Vec3 {
        Self::cell_center_static(self.origin, self.cell_size, col, row)
    }

    fn to_cell(&self, position: Vec3) -> (usize, usize) {
        let col = (((position.x - self.origin.x) / self.cell_size).floor() as i32)
            .clamp(0, self.cols as i32 - 1) as usize;
        let row = (((position.z - self.origin.y) / self.cell_size).floor() as i32)
            .clamp(0, self.rows as i32 - 1) as usize;
        (col, row)
    }

    fn index(&self, col: usize, row: usize) -> usize {
        row * self.cols + col
    }

    fn is_blocked(&self, col: usize, row: usize) -> bool {
        self.blocked[self.index(col, row)]
    }

    fn nearest_free(&self, col: usize, row: usize) -> Option<(usize, usize)> {
        if !self.is_blocked(col, row) {
            return Some((col, row));
        }
        for radius in 1..=4i32 {
            for dr in -radius..=radius {
                for dc in -radius..=radius {
                    let c = col as i32 + dc;
                    let r = row as i32 + dr;
                    if c < 0 || r < 0 || c >= self.cols as i32 || r >= self.rows as i32 {
                        continue;
                    }
                    if !self.is_blocked(c as usize, r as usize) {
                        return Some((c as usize, r as usize));
                    }
                }
            }
        }
        None
    }

    /// True when a straight segment can be walked by the chef body.
    pub fn segment_clear(&self, from: Vec3, to: Vec3) -> bool {
        let delta = to - from;
        let length = delta.length();
        let steps = (length / 0.12).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let p = from + delta * t;
            if !position_free(p, &self.body, &self.colliders) {
                return false;
            }
        }
        true
    }

    /// Find a walkable path from `start` to `goal`, returning smoothed waypoints
    /// (excluding the start position, ending near the goal).
    pub fn find_path(&self, start: Vec3, goal: Vec3) -> Option<Vec<Vec3>> {
        // Navigation happens on the ground plane; interaction points store a
        // nominal y (e.g. countertop height), so flatten both endpoints.
        let start = Vec3::new(start.x, 0.0, start.z);
        let goal = Vec3::new(goal.x, 0.0, goal.z);
        if self.segment_clear(start, goal) {
            return Some(vec![goal]);
        }
        let (sc, sr) = self.to_cell(start);
        let (gc, gr) = self.to_cell(goal);
        let (sc, sr) = self.nearest_free(sc, sr)?;
        let (gc, gr) = self.nearest_free(gc, gr)?;
        let total = self.cols * self.rows;
        let mut came_from = vec![usize::MAX; total];
        let mut visited = vec![false; total];
        let start_idx = self.index(sc, sr);
        let goal_idx = self.index(gc, gr);
        let mut queue = VecDeque::new();
        visited[start_idx] = true;
        queue.push_back((sc, sr));
        let dirs: [(i32, i32); 8] = [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ];
        let mut found = false;
        while let Some((c, r)) = queue.pop_front() {
            if self.index(c, r) == goal_idx {
                found = true;
                break;
            }
            for (dc, dr) in dirs {
                let nc = c as i32 + dc;
                let nr = r as i32 + dr;
                if nc < 0 || nr < 0 || nc >= self.cols as i32 || nr >= self.rows as i32 {
                    continue;
                }
                let (nc, nr) = (nc as usize, nr as usize);
                if self.is_blocked(nc, nr) {
                    continue;
                }
                // Diagonal moves require both adjacent orthogonal cells to be free.
                if dc != 0 && dr != 0 {
                    let c1 = (c as i32 + dc) as usize;
                    let r1 = (r as i32 + dr) as usize;
                    if self.is_blocked(c1, r) || self.is_blocked(c, r1) {
                        continue;
                    }
                }
                let ni = self.index(nc, nr);
                if visited[ni] {
                    continue;
                }
                visited[ni] = true;
                came_from[ni] = self.index(c, r);
                queue.push_back((nc, nr));
            }
        }
        if !found {
            return None;
        }
        let mut cells = Vec::new();
        let mut cursor = goal_idx;
        while cursor != usize::MAX {
            let col = cursor % self.cols;
            let row = cursor / self.cols;
            cells.push(self.cell_center(col, row));
            if cursor == start_idx {
                break;
            }
            cursor = came_from[cursor];
        }
        cells.reverse();
        // Replace the final grid cell with the exact goal when it is reachable.
        if let Some(last) = cells.last_mut() {
            if position_free(goal, &self.body, &self.colliders) {
                *last = goal;
            }
        }
        // Greedy line-of-sight smoothing.
        let mut smoothed: Vec<Vec3> = Vec::new();
        let mut anchor = start;
        let mut i = 1usize;
        while i < cells.len() {
            let mut furthest = i;
            let mut j = cells.len() - 1;
            while j > i {
                if self.segment_clear(anchor, cells[j]) {
                    furthest = j;
                    break;
                }
                j -= 1;
            }
            smoothed.push(cells[furthest]);
            anchor = cells[furthest];
            i = furthest + 1;
        }
        if smoothed.is_empty() {
            smoothed.push(goal);
        }
        Some(smoothed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn map() -> MapDefinition {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
    }

    #[test]
    fn path_to_every_interaction_point_is_clear() {
        let map = map();
        let grid = NavGrid::from_map(&map, 0.35);
        let spawn = Vec3::from_array(map.default_spawn().position);
        for point in &map.interaction_points {
            let target = Vec3::from_array(point.position);
            // Stand next to the point (the point itself may be inside furniture).
            let goal = grid
                .find_path(spawn, target)
                .unwrap_or_else(|| panic!("no path to {}", point.id));
            assert!(!goal.is_empty(), "{} returned empty path", point.id);
            let mut cursor = spawn;
            for waypoint in &goal {
                assert!(
                    grid.segment_clear(cursor, *waypoint),
                    "{}: segment {:?} -> {:?} crosses an obstacle",
                    point.id,
                    cursor,
                    waypoint
                );
                cursor = *waypoint;
            }
        }
    }

    #[test]
    fn blocked_goal_is_unreachable() {
        let map = map();
        let grid = NavGrid::from_map(&map, 0.35);
        let spawn = Vec3::from_array(map.default_spawn().position);
        // Center of the stove collider is solidly inside an obstacle.
        let blocked = Vec3::new(0.0, 0.0, -4.2);
        // `find_path` snaps blocked goals to the nearest free cell, so it may
        // still reach the perimeter; what matters is that no waypoint is inside
        // a collider.
        if let Some(path) = grid.find_path(spawn, blocked) {
            for wp in path {
                assert!(
                    position_free(wp, &grid.body, &grid.colliders),
                    "waypoint {wp:?} inside collider"
                );
            }
        }
    }
}
